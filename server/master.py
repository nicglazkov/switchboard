"""Master jobs. Persist launch tickets before dispatch, expose waiting workers and
merge only reviewed commits. See docs/features/master-agent.md for refusals."""
import hmac, hashlib, json, os, re, threading

import durable
import master_checks as checks
import fleet as fleet_mod
import senttasks as senttasks_mod

JOB_ID_RE = re.compile(r'm-[0-9a-f]{12}')
WORKER_ID_RE = re.compile(r'w-[0-9a-f]{12}')
SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
NAME_RE = re.compile(r'[A-Za-z0-9][A-Za-z0-9 _.-]{0,63}')
ACTIVE_WORKER = ('queued', 'starting', 'working', 'asked', 'merging')
ENDED_JOB = ('done', 'stopped', 'failed')
EVENTS_MAX = 200
EST_TOKENS_PER_WORKER = 60_000
EST_MIN_PER_WORKER = 6
MASTER_FEATURE = 'master_jobs'

MASTER_PROMPT = (
    "You are the master agent for Switchboard job {jid}.\n"
    "Poll workers(do='list') for events. Ask the person to answer in the worker chat. "
    "Before merging, read and review both commits. Pass head and base_head to merge. "
    "Call list before starting. Use task_id from the saved plan. Checks run automatically. Wait for a passed check before merging. Never publish or push.\n"
    "Goal: {goal}\n"
    "Repository folder: {folder}\n"
    "{base_line}"
    "{check_line}"
    "\nYour role is to plan, break the work into clear tasks, delegate implementation to worker chats, review their "
    "reports, surface questions, and merge finished branches in order. Do NOT edit project code "
    "yourself: always start workers with the workers() tool so each worker runs in its own git worktree and branch.\n"
    "Tools: call workers(do='tasks', tasks=[...]) to save the plan; workers(do='start', ...) to start a Claude or Codex "
    "worker; workers(do='list') to see all workers and events; workers(do='read', worker=...) to read a report or wait; "
    "workers(do='merge', worker=..., head=..., base_head=...) to merge a reviewed branch; workers(do='stop'|'replace', worker=...) to stop or replace a worker; "
    "workers(do='escalate', worker=..., text=...) only when you cannot answer a worker's question and need the user.\n"
    "If you need a decision from the user yourself, ask clearly in your reply."
)

WORKER_PROMPT = (
    "You are worker {wid} ({name}) for Switchboard job {jid}.\n"
    "You are working in your own git worktree on branch {branch} (from {base_branch}).\n"
    "Do the task below, commit your finished changes on branch {branch}, run relevant checks, and end with a short "
    "report under these headings: Result:, Files changed:, Checks run:, What's left:. If you are blocked and need an "
    "answer, end with your question.\n\n"
    "Task:\n{task}"
)

REPLACE_MASTER_PROMPT = (
    "You are taking over as the new master agent for Switchboard job {jid} because the previous master stopped.\n"
    "Continue coordinating from the saved state below. Do NOT edit project code directly; manage workers with the "
    "workers() tool.\n\n"
    "Poll workers(do='list') for events. Ask the person to answer in the worker chat. "
    "Before merging, read and review both commits. Pass head and base_head to merge. "
    "Call list before starting. Use task_id from the saved plan. Checks run automatically. Wait for a passed check before merging. Never publish or push.\n"
    "Goal: {goal}\n"
    "Folder: {folder} (base branch: {base_branch})\n"
    "Tasks:\n{tasks_text}\n"
    "Workers:\n{workers_text}\n"
    "{questions_text}"
    "{merges_text}"
    "Call workers(do='list') to inspect the latest state and continue."
)


def ck(machine, sid):
    return f'{machine}/{sid}'


def _topic(text, limit=56):
    s = ' '.join(str(text or '').split())
    return s if len(s) <= limit else s[:limit - 1].rstrip() + '...'


def _clean_limits(raw, fleet_machines):
    """Validates optional user-set limits. Returns ONLY what the user explicitly set (no fabricated defaults)."""
    if raw is None:
        return {}
    if not isinstance(raw, dict):
        raise ValueError('limits must be an object')
    out = {}
    int_keys = ('max_workers', 'total_workers', 'batch_size', 'usage_tokens', 'time_s',
                'min_free_mem_mb', 'min_free_disk_mb')
    for k in int_keys:
        if k in raw and raw[k] is not None:
            v = raw[k]
            if type(v) is not int or v < 1:
                raise ValueError(f'{k} must be a positive integer')
            out[k] = v
    if 'allow_home' in raw and raw['allow_home'] is not None:
        if not isinstance(raw['allow_home'], bool):
            raise ValueError('allow_home must be true or false')
        out['allow_home'] = raw['allow_home']
    if 'machines' in raw and raw['machines'] is not None:
        if not isinstance(raw['machines'], dict):
            raise ValueError('limits.machines must be an object of {machine: max_workers}')
        mc = {}
        for m, v in raw['machines'].items():
            if not isinstance(m, str) or m not in fleet_machines:
                raise ValueError(f'Unknown computer in limits.machines: {m}')
            if type(v) is not int or v < 0:
                raise ValueError(f'Limit for {m} must be 0 or a positive integer')
            mc[m] = v
        if mc:
            out['machines'] = mc
    unknown = set(raw) - set(int_keys) - {'allow_home', 'machines'}
    if unknown:
        raise ValueError(f'Unknown limit: {sorted(unknown)[0]}')
    return out


def _call_hash(jid, name, task, machine, agent, model, account, base_branch):
    payload = [jid, name or '', ' '.join(str(task or '').split()), machine or '', agent or '', model or '',
               account or '', base_branch or '']
    return hashlib.sha256(json.dumps(payload, ensure_ascii=False).encode('utf-8')).hexdigest()[:24]


def _extract_question(text):
    """If a report ends with a direct question to the master, returns the question line, else None."""
    lines = [x.strip() for x in str(text or '').splitlines() if x.strip()]
    if not lines:
        return None
    tail = lines[-1]
    if tail.endswith('?') and len(tail) >= 6:
        return tail[:400]
    return None


def serialized(method):
    """Do not wait behind an RPC or let a second operation overtake it."""
    def run(self, jid, *args, **kwargs):
        with self.lock:
            self._need_job(jid)
            gate = self.operations.setdefault(jid, threading.RLock())
        if not gate.acquire(blocking=False):
            raise self.HttpError(409, 'A job operation is still in progress. Try again after it finishes.')
        try:
            return method(self, jid, *args, **kwargs)
        finally:
            gate.release()
    return run


class MasterJobs(checks.Checks):
    """Server-side coordinator for Master Agent jobs (#186, #187, #188, #189)."""

    def __init__(self, app, http_error, log):
        self.app, self.HttpError, self.log = app, http_error, log
        self.file = app.state_dir / 'master_jobs.json'
        self.lock = threading.RLock()
        self.operations = {}
        self.poll_lock = threading.Lock()
        self.jobs = {}
        self.mem = durable.Memory(self.file, self._take)
        self._worker_keys = set()
        self._master_keys = {}
        with self.lock:
            self.mem.open()
            # A lost reply is not proof of failure. Hold the queue for explicit review.
            for job in self.jobs.values():
                for worker in job.get('workers', {}).values():
                    if worker.get('state') == 'starting' and not worker.get('job') and not worker.get('sid') and job.get('repo'):
                        worker.update(state='failed', error='Interrupted before launch. Check the worker folder.')
                if not job.get('repo') and job.get('state') == 'running':
                    job['state'] = 'paused'
                for entry in job.get('merge_queue') or []:
                    if entry.get('state') == 'merging':
                        entry.update(state='uncertain', verify_only=True, error='Check the integration branch before retrying this merge.')
            self._rebuild_index()

    def _take(self, d, status):
        self.commands = (d or {}).get('_project_commands', {})
        self.jobs = {k: v for k, v in (d or {}).items() if isinstance(v, dict) and JOB_ID_RE.fullmatch(k)}
        self._rebuild_index()

    def _save(self):  # caller holds self.lock
        self._rebuild_index()
        try:
            self.mem.save(dict(self.jobs, _project_commands=self.commands))
        except OSError:
            raise self.HttpError(503, 'Could not save the job. Check storage before continuing.')

    def _rebuild_index(self):  # caller holds self.lock
        wkeys, mkeys = set(), {}
        for jid, j in self.jobs.items():
            m = j.get('master') or {}
            if m.get('machine') and m.get('sid'):
                mkeys[ck(m['machine'], m['sid'])] = jid
            for c in self._reviews(j):
                if c.get('sid') and not c.get('waiting'):
                    wkeys.add(ck(c['machine'], c['sid']))
            for w in (j.get('workers') or {}).values():
                if w.get('machine') and w.get('sid') and w.get('state') not in ('stopped', 'failed') and m.get('status') != 'dead' and j.get('state') != 'stopping':
                    wkeys.add(ck(w['machine'], w['sid']))
        self.app.fleet.master_disk = any(j.get('state') not in ENDED_JOB and (j.get('limits') or {}).get('min_free_disk_mb')
                                         for j in self.jobs.values())
        self._worker_keys = wkeys
        self._master_keys = mkeys

    # ---- visibility & lookup helpers used by Started, Search, Browse, Reaper, Fleet
    def is_worker(self, key):
        with self.lock:
            return key in self._worker_keys

    def job_of_master(self, key):
        with self.lock:
            return self._master_keys.get(key)

    def job_of_worker(self, key):
        with self.lock:
            for jid, j in self.jobs.items():
                for wid, w in (j.get('workers') or {}).items():
                    if w.get('machine') and w.get('sid') and ck(w['machine'], w['sid']) == key:
                        return jid, wid
            return None, None

    def home_machine(self):
        """The home computer (target == 'local'), or None if none is local."""
        for name, cfg in self.app.fleet.machines.items():
            if isinstance(cfg, dict) and cfg.get('target') == 'local':
                return name
        return None

    # ---- limits, machine room, and usage (#189)
    def _machine_room(self, job, name, snap_by_name):
        """(allowed, reason, info_dict) for placing a worker on `name`."""
        limits = job.get('limits') or {}
        st = snap_by_name.get(name) or self.app.fleet.state.get(name) or {}
        online = bool(st.get('online'))
        home = self.home_machine()
        is_home = name == home
        mcaps = limits.get('machines') or {}
        mem = st.get('mem') if isinstance(st.get('mem'), dict) else {}
        disk = st.get('disk') if isinstance(st.get('disk'), dict) else {}
        free_mem = mem.get('free_mb')
        free_disk = disk.get('free_mb')
        active_here = sum(1 for w in (job.get('workers') or {}).values()
                          if w.get('machine') == name and w.get('state') in ('starting', 'working', 'asked', 'merging'))
        active_here += sum(1 for c in self._reviews(job) if c.get('machine') == name)
        running_chats = sum(1 for s in st.get('sessions') or [] if s.get('status') == 'busy')
        cap = mcaps.get(name)
        info = {'name': name, 'label': self.app._label(name), 'online': online, 'is_home': is_home,
                'free_mem_mb': free_mem, 'free_disk_mb': free_disk, 'running_chats': running_chats,
                'active_workers': active_here, 'limit': cap}
        if not online:
            return False, f'{info["label"]} is offline.', dict(info, allowed=False)
        if 'master_pinned' not in (st.get('features') or []):
            return False, 'Update Switchboard on this computer before starting workers.', dict(info, allowed=False)
        if name in mcaps and cap == 0:
            return False, f'{info["label"]} is excluded by this job\'s limits.', dict(info, allowed=False)
        if is_home and limits.get('allow_home') is not True and not (isinstance(cap, int) and cap > 0):
            return False, f'{info["label"]} is the home computer and is left out by default until allowed.', dict(info, allowed=False)
        if isinstance(cap, int) and active_here >= cap:
            return False, f'{info["label"]} reached its worker limit ({cap}).', dict(info, allowed=False)
        min_mem = limits.get('min_free_mem_mb')
        if min_mem is not None:
            if free_mem is None:
                return False, f'Free memory on {info["label"]} is unknown right now.', dict(info, allowed=False)
            if free_mem < min_mem:
                return False, f'{info["label"]} has {free_mem} MB free memory (limit {min_mem} MB).', dict(info, allowed=False)
        min_disk = limits.get('min_free_disk_mb')
        if min_disk is not None:
            if free_disk is None:
                return False, f'Free disk space on {info["label"]} is unknown right now.', dict(info, allowed=False)
            if free_disk < min_disk:
                return False, f'{info["label"]} has {free_disk} MB free disk space (limit {min_disk} MB).', dict(info, allowed=False)
        return True, None, dict(info, allowed=True)

    def _pick_machine(self, job, requested, snap_by_name):
        if requested and requested != 'auto':
            if requested not in self.app.fleet.machines:
                raise self.HttpError(400, f'Unknown computer: {requested}')
            ok, why, _ = self._machine_room(job, requested, snap_by_name)
            if not ok:
                return None, why
            return requested, None
        candidates = []
        reasons = []
        for name in self.app.fleet.order:
            ok, why, info = self._machine_room(job, name, snap_by_name)
            if ok:
                candidates.append((info['active_workers'], info['running_chats'], name))
            elif why:
                reasons.append(why)
        if not candidates:
            return None, reasons[0] if reasons else 'No computer has room for another worker right now.'
        candidates.sort()
        return candidates[0][2], None

    def _refresh_usage(self, job, snap_by_name=None):
        """Counts usage per worker and across the whole job from fleet.spend_view() and session rows."""
        spend_by_chat = {}
        try:
            view = self.app.fleet.spend_view() if hasattr(self.app.fleet, 'spend_view') else {}
            for mname, rep in (view.get('reports') or {}).items():
                for c in rep.get('chats') or []:
                    if isinstance(c, dict) and c.get('sid'):
                        weighted = int(c.get('w') or 0)
                        tokens = c.get('tokens') if type(c.get('tokens')) is int else None
                        spend_by_chat[ck(mname, c['sid'])] = {'tokens': tokens, 'weighted': weighted}
        except Exception:
            pass
        if snap_by_name is None:
            snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
        row_tokens = {}
        for mname, m in snap_by_name.items():
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                if s.get('sid') and isinstance(s.get('tokens'), (int, float)):
                    row_tokens[ck(mname, s['sid'])] = int(s['tokens'])

        def of_chat(mname, sid, prev):
            if not mname or not sid:
                return {'tokens': None, 'weighted': None}
            k = ck(mname, sid)
            current = spend_by_chat.get(k, {})
            return {'tokens': row_tokens.get(k, current.get('tokens')),
                    'weighted': current.get('weighted')}

        m = job.get('master') or {}
        m_use = of_chat(m.get('machine'), m.get('sid'), m.get('usage'))
        m['usage'] = m_use
        by_worker = {}
        w_tok = w_wt = 0
        for wid, w in (job.get('workers') or {}).items():
            u = of_chat(w.get('machine'), w.get('sid'), w.get('usage'))
            w['usage'] = u
            by_worker[wid] = dict(u)
            w_tok = w_tok + u['tokens'] if w_tok is not None and u['tokens'] is not None else None
            w_wt = w_wt + u['weighted'] if w_wt is not None and u['weighted'] is not None else None
        reviews = [of_chat(r['machine'], r['sid'], None) for r in job.get('review_chats', [])]
        def total(key, *values):
            parts = [*values, *(u[key] for u in reviews)]
            return None if None in parts else sum(parts)
        job['usage'] = {'partial': True, 'master_tokens': m_use['tokens'], 'workers_tokens': w_tok,
                        'review_tokens': total('tokens'),
                        'total_tokens': total('tokens', m_use['tokens'], w_tok),
                        'total_weighted': total('weighted', m_use['weighted'], w_wt), 'by_worker': by_worker}

    def _check_hard_limits(self, job, now):
        """Checks user-set job-wide stop-starting limits (time_s, usage_tokens, total_workers).
        Returns None if allowed, or sets job['limit_hit'] and returns the reason string."""
        limits = job.get('limits') or {}
        if limits.get('time_s') is not None:
            elapsed = int(now - (job.get('created') or now))
            if elapsed >= limits['time_s']:
                hit = {'kind': 'time_s', 'limit': limits['time_s'], 'current': elapsed, 'at': now,
                       'message': f"Time limit reached ({elapsed}s of {limits['time_s']}s). Stopped starting new work; existing workers stay as they are."}
                job['limit_hit'] = hit
                return hit['message']
        if limits.get('usage_tokens') is not None:
            cur = int((job.get('usage') or {}).get('total_tokens') or 0)
            if cur >= limits['usage_tokens']:
                hit = {'kind': 'usage_tokens', 'limit': limits['usage_tokens'], 'current': cur, 'at': now,
                       'message': f"Usage limit reached ({cur:,} of {limits['usage_tokens']:,} tokens). Stopped starting new work; existing workers stay as they are."}
                job['limit_hit'] = hit
                return hit['message']
        if limits.get('total_workers') is not None:
            count = sum(1 for w in (job.get('workers') or {}).values() if w.get('machine'))
            if count >= limits['total_workers']:
                hit = {'kind': 'total_workers', 'limit': limits['total_workers'], 'current': count, 'at': now,
                       'message': f"Worker limit reached ({count} of {limits['total_workers']}). Stopped starting new work; existing workers stay as they are."}
                job['limit_hit'] = hit
                return hit['message']
        return None

    def _must_queue(self, job):
        """True with reason when user-set max_workers or batch_size asks this worker to wait for a slot."""
        limits = job.get('limits') or {}
        workers = (job.get('workers') or {}).values()
        active = len(self._reviews(job)) + sum(1 for w in workers if w.get('state') in ('starting', 'working', 'asked', 'merging'))
        starting = sum(1 for w in workers if w.get('state') == 'starting')
        if limits.get('max_workers') is not None and active >= limits['max_workers']:
            return f"Waiting for a worker slot ({active} of {limits['max_workers']} active)."
        if limits.get('batch_size') is not None and starting >= limits['batch_size']:
            return f"Starting in batches of {limits['batch_size']} ({starting} starting now)."
        return None

    # ---- events & master notifications
    def _event(self, job, kind, text, wid=None):
        evs = job.setdefault('events', [])
        seq = (evs[-1]['seq'] + 1) if evs else 1
        ev = {'seq': seq, 'at': self.app.clock(), 'kind': kind, 'text': str(text)[:600], 'read': False}
        if wid:
            ev['wid'] = wid
        if kind in ('worker_asked', 'worker_done'):
            job['pending_event'] = seq
        evs.append(ev)
        if len(evs) > EVENTS_MAX:
            del evs[:-EVENTS_MAX]
        return ev

    def estimate(self, body):
        """POST /api/master/estimate (or POST /api/master with preview=true): shows estimate, limits, and machine room."""
        goal = body.get('goal') or ''
        if not isinstance(goal, str) or not goal.strip():
            raise self.HttpError(400, 'goal is required')
        try:
            limits = _clean_limits(body.get('limits'), self.app.fleet.machines)
        except ValueError as e:
            raise self.HttpError(400, str(e))
        tasks = body.get('tasks') if isinstance(body.get('tasks'), list) else []
        planned = body.get('planned_workers')
        if planned is not None:
            if type(planned) is not int or planned < 1 or planned > 500:
                raise self.HttpError(400, 'planned_workers must be 1 to 500')
        else:
            planned = max(1, len(tasks)) if tasks else 3
        if limits.get('total_workers') is not None:
            planned = min(planned, limits['total_workers'])
        snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
        probe = {'limits': limits, 'workers': {}}
        machines, warnings = [], []
        for name in self.app.fleet.order:
            ok, why, info = self._machine_room(probe, name, snap_by_name)
            if why:
                info['reason'] = why
            machines.append(info)
        allowed_machines = [m for m in machines if m['allowed']]
        home = self.home_machine()
        if not allowed_machines:
            warnings.append('No computer is currently available for workers. Allow the home computer or bring a computer online.')
        est_tokens = planned * EST_TOKENS_PER_WORKER
        if 'usage_tokens' in limits or 'time_s' in limits:
            warnings.append('This version cannot start jobs with token or time budgets.')
        if limits.get('usage_tokens') is not None and est_tokens > limits['usage_tokens']:
            warnings.append(f"Estimated usage ({est_tokens:,} tokens) exceeds your usage limit ({limits['usage_tokens']:,}).")
        conc = limits.get('max_workers') or max(1, len(allowed_machines) * 2)
        est_min = max(EST_MIN_PER_WORKER, int((planned / max(1, conc)) * EST_MIN_PER_WORKER))
        return {
            'ok': True, 'preview': True, 'goal': goal.strip(), 'limits': limits,
            'home_machine': home,
            'home_excluded_by_default': bool(home and limits.get('allow_home') is not True
                                             and not (limits.get('machines') or {}).get(home)),
            'estimate': {
                'planned_workers': planned,
                'estimated_tokens_per_worker': EST_TOKENS_PER_WORKER,
                'estimated_total_tokens': est_tokens,
                'estimated_minutes': est_min,
                'machines': machines,
            },
            'warnings': warnings,
        }

    def create(self, body):
        """POST /api/master: create and start a master job (or return estimate when preview=true)."""
        if body.get('preview') is True:
            return self.estimate(body)
        goal = body.get('goal')
        if not isinstance(goal, str) or not goal.strip():
            raise self.HttpError(400, 'goal is required')
        if len(goal) > 18_000:
            raise self.HttpError(400, 'goal is too long')
        folder = body.get('folder') or ''
        if not isinstance(folder, str) or len(folder) > 300:
            raise self.HttpError(400, 'bad folder')
        agent = body.get('agent') or 'claude'
        if agent not in ('claude', 'codex'):
            raise self.HttpError(400, 'master agent must be claude or codex')
        model = body.get('model') or None
        account = body.get('account') or None
        base_branch = body.get('base_branch') or None
        check_cmd = body.get('check_cmd') or None
        if check_cmd is not None and (not isinstance(check_cmd, str) or len(check_cmd) > 2000):
            raise self.HttpError(400, 'bad check_cmd')
        if check_cmd:
            raise self.HttpError(409, 'Save the project command on the job page first.')
        if body.get('allow_nested'):
            raise self.HttpError(409, 'Only the master can manage workers in this version.')
        allow_nested = body.get('allow_nested', False)
        if not isinstance(allow_nested, bool):
            raise self.HttpError(400, 'allow_nested must be true or false')
        try:
            limits = _clean_limits(body.get('limits'), self.app.fleet.machines)
            if 'usage_tokens' in limits or 'time_s' in limits:
                raise self.HttpError(409, 'This version cannot enforce token or time budgets. No changes were made.')
        except ValueError as e:
            raise self.HttpError(400, str(e))
        machine = body.get('machine')
        if machine:
            if machine not in self.app.fleet.machines:
                raise self.HttpError(400, f'Unknown computer: {machine}')
        else:
            online = [n for n in self.app.fleet.order if (self.app.fleet.state.get(n) or {}).get('online')]
            if not online:
                raise self.HttpError(409, 'No computer is online to start the master agent.')
            machine = next((n for n in online if 'master_pinned' in (self.app.fleet.state[n].get('features') or [])), online[0])
        if not (self.app.fleet.state.get(machine) or {}).get('online'):
            raise self.HttpError(409, f'{self.app._label(machine)} is offline.')
        if 'master_pinned' not in (self.app.fleet.state[machine].get('features') or []):
            raise self.HttpError(409, 'Update Switchboard on this computer before starting a master job.')
        now = self.app.clock()
        request = body.get('request_id')
        if not isinstance(request, str) or not re.fullmatch('[a-zA-Z0-9_-]{12,80}', request):
            raise self.HttpError(400, 'Supply a stable request_id and reuse it if the answer is lost.')
        fingerprint = hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest()
        jid = 'm-' + hashlib.sha256(request.encode()).hexdigest()[:12]
        with self.lock:
            if jid in self.jobs:
                return self._repeat(jid, fingerprint)
        base = self.app._call(machine, {'verb': 'wt_base', 'folder': folder, 'base_branch': base_branch})
        base_branch = base['base_branch']
        title = _topic(body.get('title') or goal)
        tasks = self._clean_tasks(body.get('tasks')) if isinstance(body.get('tasks'), list) else []
        prompt = MASTER_PROMPT.format(
            jid=jid, goal=goal.strip(), folder=folder or '(root)',
            base_line=f'Base branch: {base_branch}\n' if base_branch else '',
            check_line=f'Check command before merge: {check_cmd}\n' if check_cmd else '',
        )
        m_job, m_sid = os.urandom(6).hex(), None
        job = {
            'repo': base['repo'], 'request': fingerprint,
            'id': jid, 'goal': goal.strip(), 'title': title, 'folder': folder,
            'machine': machine, 'agent': agent, 'model': model, 'account': account,
            'base_branch': base_branch, 'check_cmd': check_cmd, 'allow_nested': allow_nested,
            'state': 'running', 'created': now, 'updated': now, 'done_at': None,
            'limits': limits, 'limit_hit': None,
            'master': {'machine': machine, 'sid': m_sid, 'job': m_job, 'agent': agent,
                       'model': model, 'account': account, 'status': 'working' if m_sid else 'starting',
                       'replaced': [], 'usage': {'tokens': 0, 'weighted': 0}},
            'workers': {}, 'tasks': tasks, 'merge_queue': [], 'events': [], 'escalated': [],
            'usage': {'partial': True, 'master_tokens': None, 'workers_tokens': 0, 'total_tokens': None, 'total_weighted': None, 'by_worker': {}},
        }
        if base_branch.lower() == 'main':
            raise self.HttpError(409, 'Choose an integration branch other than main.')
        job.update(self._policy(body, tasks))
        job['initial'] = base['head']
        if body.get('github'):
            self._import(job, body)
        if job.get('issues'):
            prompt += '\nUse only the issue IDs in workers(do="list"). Pass task_id and a short task name. Never publish.'
        if body.get('commands'):
            raise self.HttpError(400, 'Save the command for the project on the job page.')
        if job['fixed_plan']:
            prompt += '\nUse the saved task list and its exact task IDs. Do not replace the list.'
        self._event(job, 'job_started', f'Master job started on {self.app._label(machine)}.')
        with self.lock:
            if jid in self.jobs:
                return self._repeat(jid, fingerprint)
            self.jobs[jid] = job
            self._save()
        self._start_master(jid, prompt)
        self.app.bump()
        return {'ok': True, 'job': self._detail(job)}

    def _repeat(self, jid, fingerprint):
        if self.jobs[jid].get('request') != fingerprint:
            raise self.HttpError(409, 'This request ID already belongs to a different job.')
        return {'ok': True, 'again': True, 'job': self._detail(self.jobs[jid])}

    @serialized
    def _start_master(self, jid, prompt):
        j = self.jobs[jid]
        m = j['master']
        if j['state'] != 'running':
            raise self.HttpError(409, 'The job is no longer running.')
        try:
            _, sid = self._launch_chat(m['job'], m['machine'], m['agent'], j['folder'], prompt,
                                       name=f"Master: {j['title']}"[:64], model=m['model'], account=m['account'],
                                       master_job=True)
        except Exception:
            self._event(j, 'launch_unknown', 'Check the saved launch ticket before retrying.')
            with self.lock:
                self._save()
            raise
        if sid:
            with self.lock:
                m.update(sid=sid, status='working')
                self._save()
            self._grant(j)

    def _grant(self, j):
        m = j['master']
        result = self.app._call(m['machine'], {'verb': 'wt_grant', 'sid': m['sid']})
        with self.lock:
            j['grant_hash'] = hashlib.sha256(result['grant'].encode()).hexdigest()
            self._save()

    def _launch_chat(self, start_id, machine, agent, folder, prompt, name, model=None, account=None, master_job=False):
        """Starts a background Claude or Codex chat on `machine` via the helper's start RPC. Returns (job_id, sid_or_None)."""
        req = {'verb': 'start', 'job': start_id, 'folder': folder or '', 'prompt': prompt, 'name': name}
        if master_job:
            req['master_job'] = True
        if agent == 'codex':
            req['agent'] = 'codex'
            codex_opts = {}
            if model:
                codex_opts['model'] = model
            if codex_opts:
                req['codex'] = codex_opts
        else:
            req['mode'] = 'normal'
            if model:
                req['model'] = model
            if master_job:
                req['flags'] = [['--disallowed-tools', 'Edit,Write,NotebookEdit']]
        if account:
            req['account'] = account
        r = self.app._call(machine, req, timeout=60)
        return r.get('job') or start_id, r.get('sid')

    def list_jobs(self):
        """GET /api/master: summary of all master jobs."""
        with self.lock:
            snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
            rows = []
            for j in sorted(self.jobs.values(), key=lambda x: -(x.get('updated') or x.get('created') or 0)):
                self._refresh_usage(j, snap_by_name)
                rows.append(self._summary(j))
        return {'ok': True, 'jobs': rows}

    def get_job(self, jid):
        """GET /api/master/<id>: open one job in full detail (including all hidden workers)."""
        with self.lock:
            j = self._need_job(jid)
            self._refresh_usage(j)
            return {'ok': True, 'job': self._detail(j)}

    @serialized
    def pause(self, jid):
        """POST /api/master/<id>/pause: starts nothing new, keeps running workers going."""
        with self.lock:
            j = self._need_job(jid)
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                raise self.HttpError(409, f"This job is already {j['state']}.")
            j['state'] = 'paused'
            j['updated'] = self.app.clock()
            self._event(j, 'job_paused', 'Job paused by the user. Running workers continue, nothing new starts.')
            self._save()
            out = self._detail(j)
        self.app.bump()
        return {'ok': True, 'job': out}

    @serialized
    def resume(self, jid):
        """POST /api/master/<id>/resume: resumes a paused job and drains queued workers."""
        with self.lock:
            j = self._need_job(jid)
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                raise self.HttpError(409, f"This job is {j['state']} and cannot be resumed.")
            if not j.get('repo') or any(k in j['limits'] for k in ('usage_tokens', 'time_s')):
                raise self.HttpError(409, 'This older job cannot resume safely. Review its workers first.')
            j['state'] = 'running'
            j['limit_hit'] = None
            j['updated'] = self.app.clock()
            self._event(j, 'job_resumed', 'Job resumed by the user.')
            self._save()
        # A fresh poll must see the master before queued work can resume.
        self.app.bump()
        with self.lock:
            return {'ok': True, 'job': self._detail(self.jobs[jid])}

    @serialized
    def update_limits(self, jid, body):
        """POST /api/master/<id>/limits: updates user-set limits on a job."""
        try:
            limits = _clean_limits(body.get('limits'), self.app.fleet.machines)
            if 'usage_tokens' in limits or 'time_s' in limits:
                raise self.HttpError(409, 'This version cannot enforce token or time budgets. No changes were made.')
        except ValueError as e:
            raise self.HttpError(400, str(e))
        with self.lock:
            j = self._need_job(jid)
            if 'expected_limits' in body and body['expected_limits'] != j.get('limits'):
                raise self.HttpError(409, 'The limits changed. Reload the job and try again.')
            j['limits'] = limits
            j['limit_hit'] = None
            j['updated'] = self.app.clock()
            self._save()
            out = self._detail(j)
        self.app.bump()
        return {'ok': True, 'job': out}

    @serialized
    def stop(self, jid):
        """POST /api/master/<id>/stop: stops ALL workers, cancels queued work, stops master, retains worktrees."""
        with self.lock:
            j = self._need_job(jid)
            if any(e.get('state') == 'uncertain' for e in j.get('merge_queue', [])):
                self._event(j, 'merge_unknown', 'A past merge may still finish. Check the integration branch.')
            if j['state'] == 'stopped':
                return {'ok': True, 'job': self._detail(j)}
            j['state'] = 'stopping'
            j['updated'] = self.app.clock()
            workers = list((j.get('workers') or {}).items())
            master = dict(j.get('master') or {})
            base_branch = j.get('base_branch')
            # Cancel queued merge entries
            for mq in j.get('merge_queue') or []:
                if mq.get('state') == 'queued':
                    mq['state'] = 'cancelled'
            self._save()

        pending = []
        for c in self._reviews(j):
            try:
                self._confirm_stop(c)
                self._record(c, status='not checked', reason='Review stopped.')
            except Exception:
                pending.append('review')
        for wid, w in workers:
            if w['state'] == 'stopped':
                continue
            try:
                self._stop_worker_remote(jid, wid, w, base_branch)
            except Exception:
                pending.append(wid)
        if master.get('status') not in ('dead', 'stopped'):
            try:
                self._confirm_stop(master)
            except Exception:
                pending.append('master')
            else:
                with self.lock:
                    j['master']['status'] = 'stopped'
                    self._save()
        if pending:
            raise self.HttpError(409, 'Some chats may still be running. Reconnect their computers and retry Stop.')
        for entry in j.get('merge_queue', []):
            if entry.get('state') != 'uncertain':
                continue
            if 'master_pinned' not in (self.app.fleet.state[j['machine']].get('features') or []):
                raise self.HttpError(409, 'Chats stopped. Reconnect the integration computer to verify the last merge.')
            verified = self.app._call(j['machine'], dict(verb='wt_merge', verify_only=True,
                repo=j['repo'], folder=j['folder'], job_id=jid, branch=entry['branch'],
                base_branch=entry['base_branch'], head=entry.get('head'), base_head=entry.get('base_head')))
            if not verified.get('already_merged'):
                raise self.HttpError(409, 'Chats stopped. Check the unconfirmed merge on the integration computer.')
            with self.lock:
                entry.update(state='merged', sha=verified['sha'], finished_at=self.app.clock(), error=None)
                self._save()
        now = self.app.clock()
        with self.lock:
            j = self.jobs[jid]
            j['state'] = 'stopped'
            j['done_at'] = now
            j['updated'] = now
            j['master']['status'] = 'stopped'
            self._event(j, 'job_stopped', 'Job stopped. All workers and master were stopped.')
            self._save()
            out = self._detail(j)
        self.app.bump()
        return {'ok': True, 'job': out}

    @serialized
    def replace_master(self, jid, body=None):
        """POST /api/master/<id>/replace_master: starts a new master from the saved job state when the old one died."""
        body = body or {}
        with self.lock:
            j = self._need_job(jid)
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                raise self.HttpError(409, f"This job is {j['state']}.")
            old = dict(j.get('master') or {})
            if not old.get('job') or body.get('expected_job') != old['job']:
                raise self.HttpError(409, 'The master changed. Reload the job before replacing it.')
            machine = body.get('machine') or old.get('machine') or j['machine']
            agent = body.get('agent') or old.get('agent') or j['agent']
            if agent not in ('claude', 'codex'):
                raise self.HttpError(400, 'master agent must be claude or codex')
            model = body.get('model') if 'model' in body else old.get('model')
            account = body.get('account') if 'account' in body else old.get('account')
            if machine not in self.app.fleet.machines or not (self.app.fleet.state.get(machine) or {}).get('online'):
                raise self.HttpError(409, f'{self.app._label(machine)} is offline.')
            if 'master_pinned' not in (self.app.fleet.state[machine].get('features') or []):
                raise self.HttpError(409, 'Update Switchboard on this computer before replacing the master.')
            prompt = self._replace_prompt(j)
            folder = j['folder']
            title = j['title']
        if old.get('status') != 'dead' or j['state'] != 'running':
            raise self.HttpError(409, 'Replace only a confirmed stopped master in a running job.')
        new_job, new_sid = os.urandom(6).hex(), None
        now = self.app.clock()
        with self.lock:
            j = self.jobs[jid]
            replaced = list((j.get('master') or {}).get('replaced') or [])
            if old.get('sid'):
                replaced.append({'machine': old.get('machine'), 'sid': old.get('sid'), 'replaced_at': now})
            j.pop('grant_hash', None)
            j['master'] = {'machine': machine, 'sid': new_sid, 'job': new_job, 'agent': agent,
                           'model': model, 'account': account, 'status': 'working' if new_sid else 'starting',
                           'replaced': replaced, 'usage': {'tokens': 0, 'weighted': 0}}
            j['updated'] = now
            self._event(j, 'master_replaced', f'Master replaced on {self.app._label(machine)} from saved job state.')
            self._save()
        self._start_master(jid, prompt)
        with self.lock:
            out = self._detail(j)
        self.app.bump()
        return {'ok': True, 'job': out}

    def _replace_prompt(self, job):
        tasks = job.get('tasks') or []
        tasks_text = '\n'.join(f"- [{t.get('status', 'todo')}] {t.get('id', '')}: {t.get('title', '')}" for t in tasks) or '(none saved yet)'
        workers = (job.get('workers') or {}).values()
        w_lines = []
        for w in workers:
            line = f"- {w['id']} ({w.get('name', '')}, {w.get('agent')}, {w.get('machine')}, branch {w.get('branch')}): state={w.get('state')}"
            if w.get('report'):
                line += f" | last report: {_topic(w['report'], 160)}"
            if w.get('error'):
                line += f" | error: {_topic(w['error'], 120)}"
            w_lines.append(line)
        workers_text = '\n'.join(w_lines) or '(no workers yet)'
        qs = [f"- {w['id']} ({w.get('name', '')}): {w['question']['text']}"
              for w in workers if isinstance(w.get('question'), dict) and not w['question'].get('answered')]
        questions_text = ('Unanswered worker questions:\n' + '\n'.join(qs) + '\n') if qs else ''
        mq = [f"- {m['wid']} ({m['branch']}): {m['state']}" for m in job.get('merge_queue') or [] if m.get('state') != 'merged']
        merges_text = ('Pending merges:\n' + '\n'.join(mq) + '\n') if mq else ''
        return REPLACE_MASTER_PROMPT.format(
            jid=job['id'], goal=job['goal'], folder=job['folder'] or '(root)',
            base_branch=job.get('base_branch') or '(default)',
            tasks_text=tasks_text, workers_text=workers_text,
            questions_text=questions_text, merges_text=merges_text,
        )

    @serialized
    def answer_escalated(self, jid, body):
        """POST /api/master/<id>/answer: user answers an escalated worker question."""
        raise self.HttpError(409, 'Open the worker chat and answer its current question there. Nothing was sent.')

    def tool(self, body):
        """POST /api/master/tool: called by the `workers` MCP tool from a master (or nested-allowed worker) chat."""
        do = body.get('do')
        src = body.get('from') if isinstance(body.get('from'), dict) else {}
        fm, fsid = src.get('machine'), src.get('sid')
        if not isinstance(fm, str) or not isinstance(fsid, str) or not SID_RE.fullmatch(fsid):
            raise self.HttpError(400, 'from.machine and from.sid are required')
        caller_key = ck(fm, fsid)
        jid = body.get('job')
        with self.lock:
            if jid:
                j = self._need_job(jid)
            else:
                jid = self._master_keys.get(caller_key)
                if not jid:
                    w_jid, _ = self.job_of_worker(caller_key)
                    jid = w_jid
                if not jid:
                    raise self.HttpError(403, 'This chat is not the master of any Switchboard job.')
                j = self.jobs[jid]
        return self._authorized(jid, caller_key, body)

    @serialized
    def _authorized(self, jid, caller_key, body):
        do = body.get('do')
        with self.lock:
            j = self.jobs[jid]
            proof = body.get('grant')
            if (self._master_keys.get(caller_key) != jid or not isinstance(proof, str)
                    or not hmac.compare_digest(j.get('grant_hash', ''), hashlib.sha256(proof.encode()).hexdigest())
                    or j['master'].get('status') in ('dead', 'stopped')):
                raise self.HttpError(403, 'Only this job’s current master can manage workers.')
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                raise self.HttpError(409, 'This job is stopping or finished.')
            if do in ('start', 'merge', 'replace'):
                if j['state'] != 'running':
                    raise self.HttpError(409, 'This job is paused.')
                if body.get('check_cmd') is not None and body['check_cmd'] != j.get('check_cmd'):
                    raise self.HttpError(403, 'Only the person starting the job can choose its check command.')
                if body.get('base_branch') is not None and body['base_branch'] != j.get('base_branch'):
                    raise self.HttpError(403, 'Use the base branch chosen for this job.')
        if do == 'start':
            return self._tool_start(jid, body)
        if do == 'message':
            return self._tool_message(jid, body)
        if do == 'read':
            return self._tool_read(jid, body)
        if do == 'stop':
            return self._tool_stop(jid, body)
        if do == 'replace':
            return self._tool_replace(jid, body)
        if do == 'list':
            return self._tool_list(jid)
        if do == 'merge':
            return self._tool_merge(jid, body)
        if do == 'escalate':
            return self._tool_escalate(jid, body)
        if do == 'tasks':
            return self._tool_tasks(jid, body)
        raise self.HttpError(400, f'Unknown workers action: {do}')

    def _tool_start(self, jid, body, replaces=None):
        task = body.get('task')
        if not isinstance(task, str) or not task.strip():
            raise self.HttpError(400, 'task is required')
        if len(task) > 18_000:
            raise self.HttpError(400, 'task is too long')
        agent = body.get('agent') or 'claude'
        if agent not in ('claude', 'codex'):
            raise self.HttpError(400, 'worker agent must be claude or codex')
        model = body.get('model') or None
        account = body.get('account') or None
        req_machine = body.get('machine') or 'auto'
        name = body.get('name') or _topic(task, 32)
        if not isinstance(name, str) or len(name) > 64:
            raise self.HttpError(400, 'bad worker name')
        task_id = body.get('task_id') or None
        call_id = body.get('call_id') or None
        now = self.app.clock()

        with self.lock:
            j = self._need_job(jid)
            folder = body.get('folder') if body.get('folder') is not None else j['folder']
            if folder != j['folder']:
                raise self.HttpError(409, 'Workers must use the job repository.')
            base_branch = j.get('base_branch')
            check_cmd = j.get('check_cmd')
            if task_id is not None and not isinstance(task_id, str):
                raise self.HttpError(400, 'Choose a task ID.')
            if j.get('fixed_plan') and task_id not in j['modes']:
                raise self.HttpError(409, 'Choose a task from the approved plan.')
            if j.get('issues'):
                task = f'Issue assignment {task_id}'
                name = task[:64]
            call_key = f'id:{call_id}' if isinstance(call_id, str) and call_id else _call_hash(
                jid, name, task, req_machine, agent, model, account, base_branch)
            # Idempotency: a repeated call NEVER starts a second copy!
            if not replaces:
                for existing in (j.get('workers') or {}).values():
                    if existing.get('call_key') == call_key:
                        if (existing['task'], existing['name'], existing['agent'], existing.get('model'), existing.get('req_machine'), existing.get('task_id'), existing.get('requested_account')) != (
                                task.strip(), name, agent, model, req_machine, task_id, account):
                            raise self.HttpError(409, 'That call ID already belongs to a different worker request.')
                        return {'ok': True, 'again': True, 'worker': self._worker_view(existing)}
            if j['state'] == 'paused':
                raise self.HttpError(409, 'This job is paused, so no new workers can start.')
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                raise self.HttpError(409, f"This job is {j['state']}, so no new workers can start.")
            self._refresh_usage(j)
            hit = self._check_hard_limits(j, now)
            if hit:
                self._event(j, 'limit_hit', hit)
                self._save()
                raise self.HttpError(409, hit)
            snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
            queue_why = self._must_queue(j)
            picked, pick_why = (None, None) if queue_why else self._pick_machine(j, req_machine, snap_by_name)
            if not queue_why and not picked:
                if req_machine != 'auto':
                    raise self.HttpError(409, pick_why or 'That computer cannot take a worker right now.')
                queue_why = pick_why

            wid = 'w-' + os.urandom(6).hex()
            branch = f'sb/{jid}/{wid}'
            w = {
                'id': wid, 'name': name, 'task': task.strip(), 'task_id': task_id, 'call_key': call_key,
                'requested_account': account, 'req_machine': req_machine, 'machine': picked, 'agent': agent, 'model': model, 'account': account,
                'repo_folder': folder, 'worktree': None, 'worktree_path': None, 'branch': branch,
                'base_branch': base_branch, 'check_cmd': check_cmd,
                'sid': None, 'job': None, 'state': 'queued' if queue_why else 'starting',
                'question': None, 'report': None, 'error': None, 'note': queue_why,
                'usage': {'tokens': 0, 'weighted': 0},
                'replaces': replaces, 'replaced_by': None,
                'created': now, 'started_at': None, 'done_at': None, 'notified_state': None,
            }
            prompt, claim = self._claim_task(j, task_id, task, replaces)
            w.update(mode=j.get('modes', {}).get(task_id, 'review'), claim=claim)
            w['assigned_task'] = prompt
            if (j.get('final') or {}).get('status') == 'checking':
                raise self.HttpError(409, 'Wait for the final review before adding work.')
            j.pop('final', None)
            j['workers'][wid] = w
            if replaces:
                # Persist both sides before the launch RPC. Its answer can be lost.
                j['workers'][replaces]['replaced_by'] = wid
                j['workers'][replaces].pop('replacement_requested', None)
            j['updated'] = now
            if task_id:
                for t in j.get('tasks') or []:
                    if t.get('id') == task_id:
                        t['worker_id'] = wid
                        t['branch'] = branch
                        if t.get('status') in (None, 'todo', 'pending'):
                            t['status'] = 'in_progress'
            self._save()

        if queue_why:
            self.app.bump()
            return {'ok': True, 'again': False, 'worker': self._worker_view(w)}
        return self._start_worker_now(jid, wid)

    def _start_worker_now(self, jid, wid):
        """Creates the worker's dedicated git worktree and launches its Claude/Codex chat."""
        with self.lock:
            j = self.jobs.get(jid)
            if not j or wid not in (j.get('workers') or {}):
                raise self.HttpError(404, 'Worker not found.')
            w = dict(j['workers'][wid])
        machine = w['machine']
        try:
            base = self.app._call(j['machine'], {'verb': 'wt_base', 'folder': j['folder'], 'base_branch': j['base_branch']})
            if base['repo'] != j['repo']:
                raise self.HttpError(409, 'The job repository moved. Check its folder.')
            with self.lock:
                j['workers'][wid].update(worktree=f'wt:{jid}/{wid}', start_head=base['head'])
                self._save()
            wt = self.app._call(machine, {
                'verb': 'wt_create', 'agent': w['agent'], 'account': w.get('account'), 'base_head': base['head'], 'folder': w['repo_folder'], 'job_id': jid,
                'worker_id': wid, 'branch': w['branch'],
                **({'base_branch': w['base_branch']} if w.get('base_branch') else {}),
            }, timeout=60)
            base_branch = wt.get('base_branch') or w.get('base_branch') or 'main'
            wt_spec = wt['worktree']
            prompt = WORKER_PROMPT.format(
                wid=wid, name=w['name'], jid=jid, branch=w['branch'],
                base_branch=base_branch, task=w.get('assigned_task', w['task']),
            )
            ticket = os.urandom(6).hex()
            with self.lock:
                cur = j['workers'][wid]
                cur.update(worktree=wt_spec, worktree_path=wt.get('path'), repo=wt['repo'], base_branch=base_branch)
                self._save()
                if wt.get('needs_approval') is not False:
                    raise self.HttpError(409, 'This worker folder needs approval. No chat started. Review the saved folder.')
                w['account'] = wt.get('account') or w['account']
                cur.update(job=ticket, started_at=self.app.clock(), account=w['account'])
                self._save()
            c_job, c_sid = self._launch_chat(ticket, machine, w['agent'], wt_spec, prompt,
                                             name=f"{w['name']} ({jid})"[:64],
                                             model=w.get('model'), account=w.get('account'))
        except Exception as e:
            with self.lock:
                cur = self.jobs[jid]['workers'].get(wid)
                if cur:
                    cur['state'] = 'starting' if cur.get('job') and (not isinstance(e, self.HttpError) or getattr(e, 'maybe_delivered', False)) else 'failed'
                    cur['error'] = str(e)[:400]
                    if cur['state'] == 'starting':
                        self._event(self.jobs[jid], 'launch_unknown', 'Checking the saved worker launch ticket.', wid=wid)
                    else:
                        cur['done_at'] = self.app.clock()
                        self._event(self.jobs[jid], 'worker_failed', cur['error'], wid=wid)
                    self._save()
            self.app.bump()
            raise self.HttpError(409, f'Could not start worker: {e}')

        now = self.app.clock()
        with self.lock:
            j = self.jobs[jid]
            cur = j['workers'][wid]
            cur.update(worktree=wt_spec, worktree_path=wt.get('path'), base_branch=base_branch,
                       job=c_job, sid=c_sid, state='working' if c_sid else 'starting',
                       note=None)
            if not j.get('base_branch'):
                j['base_branch'] = base_branch
            j['updated'] = now
            self._event(j, 'worker_started', f"Started {cur['agent']} worker {wid} ({cur['name']}) on {self.app._label(machine)} branch {cur['branch']}.", wid=wid)
            self._save()
            view = self._worker_view(cur)
        self.app.bump()
        return {'ok': True, 'again': False, 'worker': view}

    def _tool_message(self, jid, body):
        wid, key, text = body.get('worker'), body.get('call_id'), body.get('text')
        if not isinstance(wid, str) or not isinstance(key, str) or not key.strip() or len(key) > 128:
            raise self.HttpError(400, 'Supply the worker and a stable call_id for this message.')
        if not isinstance(text, str) or not text.strip() or len(text) > 20000:
            raise self.HttpError(400, 'Write a message of up to 20,000 characters.')
        digest = hashlib.sha256(json.dumps([wid, text]).encode()).hexdigest()
        with self.lock:
            j = self._need_job(jid)
            w = self._need_worker(j, wid)
            old = j.get('followups', {}).get(key)
            if old:
                if old['digest'] != digest:
                    raise self.HttpError(409, 'That call_id was used for another message.')
                if not old.get('accepted'):
                    raise self.HttpError(409, 'The message may have arrived. Check the worker chat.')
                return {'ok': True, 'again': True, 'worker': self._worker_view(w)}
            if (j['state'] != 'running' or w['state'] != 'done' or not w.get('sid')
                    or (w.get('check') or {}).get('status') == 'checking'
                    or any(q['wid'] == wid and q['state'] in ('queued', 'merging', 'uncertain') for q in j['merge_queue'])):
                raise self.HttpError(409, 'Wait for an idle worker with no pending check or merge.')
            machine, sid = w['machine'], w['sid']
            if 'worker_followup' not in self.app.fleet.state.get(machine, {}).get('features', []):
                raise self.HttpError(409, 'Update the worker computer before sending a follow-up.')
            self._refresh_usage(j)
            reason = self._check_hard_limits(j, self.app.clock()) or self._must_queue(j)
            if reason or not self._machine_room(j, machine, {})[0]:
                raise self.HttpError(409, reason or 'The worker computer is unavailable.')
            # Save the reservation and invalidate review before a reply can be lost.
            receipt = j.setdefault('followups', {})[key] = {'digest': digest}
            ticket = os.urandom(6).hex()
            previous = dict(w)
            for field in ('check', 'pr_head', 'report_parts', 'done_at'):
                w.pop(field, None)
            w.update(state='working', started_at=self.app.clock(), retry_ticket=ticket, report=None,
                     error=None, note='Check the worker chat to confirm delivery.')
            try:
                self._save()
            except Exception:
                j['followups'].pop(key)
                w.clear()
                w.update(previous)
                raise
        try:
            reply = self.app._call(machine, dict(verb='resume', sid=sid, job=ticket, message=True,
                                                relaunch=True, check_retry=True, prompt=text))
        except Exception as e:
            if isinstance(e, self.HttpError) and not e.maybe_delivered:
                with self.lock:
                    if w.get('retry_ticket') == ticket:
                        w.clear()
                        w.update(previous)
                        j['followups'].pop(key)
                        self._save()
                raise
            raise self.HttpError(409, 'The message may have arrived. Check the worker chat.') from None
        with self.lock:
            if not isinstance(reply, dict) or reply.get('ok') is not True:
                raise self.HttpError(409, 'Delivery is unconfirmed. Check the worker chat.')
            receipt['accepted'] = True
            self._save()
            return {'ok': True, 'again': False, 'worker': self._worker_view(w)}

    def _tool_read(self, jid, body):
        wid = body.get('worker')
        if not isinstance(wid, str) or not WORKER_ID_RE.fullmatch(wid):
            raise self.HttpError(400, 'worker id looks like w-1a2b3c4d5e6f')
        self._poll_worker(jid, wid)
        with self.lock:
            j = self._need_job(jid)
            w = self._need_worker(j, wid)
            self._refresh_usage(j)
            view = self._worker_view(w)
        if w['state'] in ('done', 'conflict'):
            status = self.app._call(w['machine'], {'verb': 'wt_status', 'worktree': w['worktree']})
            base = self.app._call(j['machine'], {'verb': 'wt_base', 'folder': j['folder'], 'base_branch': j['base_branch']})
            view.update(head=status['head'], dirty=status['dirty'], base_head=base['head'])
        return {'ok': True, 'worker': view}

    def _tool_stop(self, jid, body):
        wid = body.get('worker')
        if not isinstance(wid, str) or not WORKER_ID_RE.fullmatch(wid):
            raise self.HttpError(400, 'worker id looks like w-1a2b3c4d5e6f')
        with self.lock:
            j = self._need_job(jid)
            w = dict(self._need_worker(j, wid))
            base = w.get('base_branch') or j.get('base_branch')
            if (w.get('check') or {}).get('status') == 'checking':
                raise self.HttpError(409, 'Wait for the review, or stop the job.')
            if w['state'] == 'merging':
                raise self.HttpError(409, 'Check the merge result before stopping this worker.')
        if w['state'] == 'queued':
            with self.lock:
                cur = self.jobs[jid]['workers'][wid]
                cur['state'] = 'stopped'
                cur['done_at'] = self.app.clock()
                self._save()
                view = self._worker_view(cur)
        else:
            view = self._stop_worker_remote(jid, wid, w, base)
        self.app.bump()
        return {'ok': True, 'worker': view}

    def _confirm_stop(self, record):
        sid = record.get('sid')
        if not sid and record.get('job'):
            result = self.app._call(record['machine'], {'verb': 'job', 'master_ticket': True, 'id': record['job']})
            sid = result.get('sid')
            if not sid:
                raise self.HttpError(409, 'The launch is unresolved. Check the computer and retry Stop.')
        if sid:
            self.app._call(record['machine'], {'verb': 'stop', 'sid': sid}, timeout=30)

    def _stop_worker_remote(self, jid, wid, w, base_branch):
        self._confirm_stop(w)
        with self.lock:
            j = self.jobs[jid]
            cur = j['workers'][wid]
            cur.update(state='stopped', done_at=self.app.clock())
            for esc in j.get('escalated', []):
                if esc['wid'] == wid:
                    esc['cancelled'] = True
            if w.get('worktree'):
                cur['note'] = 'Worktree kept. Check for uncommitted changes and unmerged commits before removing it.'
            self._event(j, 'worker_stopped', f'Stopped worker {wid}.', wid=wid)
            self._save()
            return self._worker_view(cur)

    def _tool_replace(self, jid, body):
        wid = body.get('worker')
        if not isinstance(wid, str) or not WORKER_ID_RE.fullmatch(wid):
            raise self.HttpError(400, 'worker id looks like w-1a2b3c4d5e6f')
        with self.lock:
            j = self._need_job(jid)
            old = dict(self._need_worker(j, wid))
            if old.get('replaced_by'):
                return {'ok': True, 'again': True, 'replaced': wid, 'worker': self._worker_view(j['workers'][old['replaced_by']])}
            req_agent = body.get('agent')
            req_machine = body.get('machine')
            if (req_agent is not None and (not isinstance(req_agent, str) or req_agent not in ('claude', 'codex'))
                    or (req_machine is not None and (not isinstance(req_machine, str) or (req_machine or 'auto') not in ('auto', *self.app.fleet.machines)))):
                raise self.HttpError(400, 'Choose a supported agent and computer before replacing the worker.')
            if (old.get('check') or {}).get('status') == 'checking':
                raise self.HttpError(409, 'Wait for the review before replacing the worker.')
            if old.get('state') in ('merging', 'merged') or (j.get('final') or {}).get('status') == 'checking':
                raise self.HttpError(409, 'Wait for the review or merge to finish.')
            self._refresh_usage(j)
            hit = self._check_hard_limits(j, self.app.clock())
            if hit:
                raise self.HttpError(409, hit)
            agent = body.get('agent') or old.get('agent') or 'claude'
            same_agent = agent == old.get('agent')
            task = body.get('task') if body.get('task') is not None else old['task']
            name = body.get('name') if body.get('name') is not None else f"{old['name']} (2)"[:64]
            if not isinstance(task, str) or not task.strip() or len(task) > 18000:
                raise self.HttpError(400, 'Choose a valid replacement task.')
            if not isinstance(name, str) or not name.strip() or len(name) > 64:
                raise self.HttpError(400, 'Choose a valid replacement name.')
            for key in ('model', 'account'):
                if body.get(key) is not None and (not isinstance(body[key], str) or not body[key].strip()):
                    raise self.HttpError(400, 'Choose a valid model and account.')
            if not same_agent and old.get('account') and not body.get('account'):
                raise self.HttpError(409, 'Choose the replacement agent’s account first.')
            base = old.get('base_branch') or j.get('base_branch')
            new_body = {
                'task': task, 'name': name, 'task_id': old.get('task_id'), 'agent': agent,
                'model': body.get('model') or (old.get('model') if same_agent else None),
                'account': body.get('account') or old.get('account'),
                'machine': body.get('machine') or old.get('req_machine') or 'auto',
                'folder': old.get('repo_folder'), 'base_branch': base, 'check_cmd': old.get('check_cmd'),
            }
        # _authorized serializes job operations. A refused stop must leave the replacement retryable.
        if old.get('state') != 'stopped':
            self._stop_worker_remote(jid, wid, old, base)
        res = self._tool_start(jid, new_body, replaces=wid)
        new_wid = res['worker']['id']
        with self.lock:
            j = self.jobs[jid]
            self._event(j, 'worker_replaced', f'Worker {wid} replaced by {new_wid}.', wid=new_wid)
            self._save()
        return {'ok': True, 'replaced': wid, 'worker': res['worker']}

    def _tool_list(self, jid):
        with self.lock:
            j = self._need_job(jid)
            self._refresh_usage(j)
            # Return the retained log on retries too. Clients deduplicate by sequence.
            return {
                'ok': True, 'job': self._summary(j),
                'workers': [self._worker_view(w) for w in (j.get('workers') or {}).values()],
                'tasks': self._plan(j), 'check_summary': checks.summary(j), 'final': {k: v for k, v in j['final'].items() if k != 'pictures'} if j.get('final') else None,
                'merge_queue': list(j.get('merge_queue') or []),
                'events': [dict(e) for e in j.get('events') or []],
            }

    def _tool_merge(self, jid, body):
        """Queues a finished worker's branch in the single ordered merge queue and drains it."""
        wid = body.get('worker')
        if not isinstance(wid, str) or not WORKER_ID_RE.fullmatch(wid):
            raise self.HttpError(400, 'worker id looks like w-1a2b3c4d5e6f')
        with self.lock:
            j = self._need_job(jid)
            w = self._need_worker(j, wid)
            head, base_head = body.get('head'), body.get('base_head')
            if not all(isinstance(x, str) and re.fullmatch('[0-9a-f]{40}|[0-9a-f]{64}', x) for x in (head, base_head)):
                raise self.HttpError(409, 'Review the worker and integration commits and supply both full commit IDs.')
            for prior in j.get('merge_queue', []):
                if prior['wid'] == wid and prior.get('state') in ('merged', 'queued', 'merging', 'uncertain'):
                    if (prior.get('head'), prior.get('base_head')) != (head, base_head):
                        raise self.HttpError(409, 'This merge already names different commits. Check its result.')
            if w['state'] == 'merged':
                return {'ok': True, 'merged': True, 'already_merged': True, 'worker': self._worker_view(w)}
            if w['state'] not in ('done', 'merging', 'conflict'):
                raise self.HttpError(409, 'Wait for the worker to finish before merging.')
            verifying = any(x.get('wid') == wid and x.get('state') == 'uncertain' for x in j['merge_queue'])
            if not verifying and (j['base_branch'].lower() == 'main' or not checks.allowed(w, head, base_head)):
                raise self.HttpError(409, 'Wait for a passed check on these commits or ask a person to merge without a check.')
            if not verifying and w.get('claim') and not (w.get('check') or {}).get('override') and w.get('pr_head') != head:
                raise self.HttpError(409, 'Ask the person to open the issue pull request on the job page first.')
            if not w.get('branch'):
                raise self.HttpError(409, f'Worker {wid} has no branch to merge.')
            mq = j.setdefault('merge_queue', [])
            uncertain = next((x for x in mq if x.get('state') == 'uncertain'), None)
            if uncertain:
                if uncertain['wid'] != wid:
                    raise self.HttpError(409, uncertain['error'])
                uncertain.update(state='queued', error=None)
            existing = next((x for x in mq if x.get('wid') == wid and x.get('state') in ('queued', 'merging')), None)
            if existing is None:
                entry = {
                    'id': 'mg-' + os.urandom(4).hex(), 'wid': wid, 'head': head, 'base_head': base_head, 'branch': w['branch'],
                    'machine': w['machine'], 'repo_folder': w['repo_folder'],
                    'base_branch': w.get('base_branch') or j.get('base_branch'),
                    'check_cmd': j.get('check_cmd'),
                    'state': 'queued', 'error': None, 'files': [], 'sha': None,
                    'enqueued_at': self.app.clock(), 'finished_at': None,
                }
                mq.append(entry)
                w['state'] = 'merging'
                j['updated'] = self.app.clock()
                self._save()
        self._drain_merges(jid)
        with self.lock:
            j = self.jobs[jid]
            w = j['workers'][wid]
            last = next((x for x in reversed(j.get('merge_queue') or []) if x.get('wid') == wid), None)
            return {'ok': last['state'] not in ('failed', 'uncertain'), 'merge': last, 'worker': self._worker_view(w),
                    'error': last.get('error')}

    @serialized
    def _drain_merges(self, jid):
        """Processes queued merges for `jid` strictly one piece at a time in FIFO order."""
        while True:
            with self.lock:
                j = self.jobs.get(jid)
                if not j or j['state'] != 'running' or j['master'].get('status') == 'dead':
                    return
                if any(x.get('state') in ('merging', 'uncertain') for x in j.get('merge_queue') or []):
                    return  # An interrupted merge needs reconciliation before the next one.
                nxt = next((x for x in j.get('merge_queue') or [] if x.get('state') == 'queued'), None)
                if nxt is None:
                    return
                nxt['state'] = 'merging'
                entry = dict(nxt)
                int_machine = j['machine']
                int_folder = j['folder']
                wid = entry['wid']
                w = dict((j.get('workers') or {}).get(wid) or {})
                self._save()
            # If worker ran on a different computer, transfer its branch via git bundle -> local branch
            err_msg, res, submitted = None, None, False
            try:
                if 'master_pinned' not in (self.app.fleet.state[int_machine].get('features') or []):
                    raise self.HttpError(409, 'Update the integration computer before merging.')
                if not entry.get('verify_only') and (entry['base_branch'].lower() == 'main' or
                        not checks.allowed(w, entry.get('head'), entry.get('base_head'))):
                    raise self.HttpError(409, 'Check these commits before merging.')
                if not entry.get('head') or not entry.get('base_head') or j.get('check_cmd'):
                    raise self.HttpError(409, 'Review this older merge manually.')
                status = self.app._call(w['machine'], {'verb': 'wt_status', 'worktree': w['worktree']})
                if (status.get('dirty') is not False or status.get('branch') != w['branch']
                        or status.get('head') != entry['head'] or status.get('repo') != w.get('repo')):
                    raise self.HttpError(409, 'The worker changed or has unsaved work. Review it again.')
                if entry['machine'] != int_machine:
                    bun = self.app._call(entry['machine'], {
                        'verb': 'wt_bundle', 'folder': entry['repo_folder'], 'branch': entry['branch'],
                        **({'base_branch': entry['base_branch']} if entry.get('base_branch') else {}),
                    }, timeout=120)
                    if bun.get('head') != entry['head']:
                        raise self.HttpError(409, 'The remote commit changed. Review it again.')
                    self.app._call(int_machine, {
                        'verb': 'wt_fetch', 'repo': j['repo'], 'head': entry['head'], 'folder': int_folder, 'branch': entry['branch'], 'data': bun['data'],
                    }, timeout=120)
                with self.lock:
                    if j['state'] != 'running' or j['workers'][wid]['state'] != 'merging':
                        nxt['state'] = 'queued' if j['state'] == 'paused' and j['workers'][wid]['state'] == 'merging' else 'cancelled'
                        self._save()
                        return
                submitted = True
                res = self.app._call(int_machine, {
                    'verify_only': entry.get('verify_only', False),
                    'verb': 'wt_merge', 'head': entry['head'], 'base_head': entry['base_head'], 'repo': j['repo'], 'folder': int_folder, 'job_id': jid, 'branch': entry['branch'],
                    **({'base_branch': entry['base_branch']} if entry.get('base_branch') else {}),
                    **({'check_cmd': j['check_cmd']} if j.get('check_cmd') else {}),
                }, timeout=360)
            except Exception as e:
                err_msg = str(e)[:400]
            now = self.app.clock()
            with self.lock:
                j = self.jobs.get(jid)
                if not j:
                    return
                cur_entry = next((x for x in j.get('merge_queue') or [] if x.get('id') == entry['id']), None)
                cur_w = (j.get('workers') or {}).get(wid)
                if err_msg or not res:
                    uncertain = submitted or entry.get('verify_only')
                    if cur_entry:
                        cur_entry.update(state='uncertain' if uncertain else 'failed', verify_only=uncertain, error=err_msg or 'Check the integration branch before retrying.')
                    if cur_w:
                        cur_w.update(state='merging' if uncertain else 'done', error=err_msg or 'Check the integration branch before retrying.')
                    self._event(j, 'merge_failed', f"Merge of {wid} ({entry['branch']}) failed: {err_msg}", wid=wid)

                elif res.get('merged'):
                    if cur_entry:
                        cur_entry.update(state='merged', sha=res.get('sha'), finished_at=now)
                    if cur_w:
                        if j.get('final'):
                            j.pop('final')
                        cur_w.update(state='merged', done_at=now, error=None, note=f"Merged into {res.get('base_branch')}.")
                        if cur_w.get('task_id'):
                            for t in j.get('tasks') or []:
                                if t.get('id') == cur_w['task_id']:
                                    t['status'] = 'done'
                                    t['merged_at'] = now
                    for other in j['workers'].values():
                        previous = other.get('check') or {}
                        if other['state'] == 'done' and previous.get('status') == 'passed':
                            previous.update(status='not checked', reason='The integration branch changed. Run the check again.')
                    self._event(j, 'merge_ok', f"Merged worker {wid} ({entry['branch']}) into {res.get('base_branch')}.", wid=wid)
                else:
                    kind = 'conflict' if res.get('conflict') else 'check_failed'
                    why = res.get('error') or 'Merge did not pass.'
                    if cur_entry:
                        cur_entry.update(state=kind, error=why, files=res.get('files') or [], finished_at=now)
                    if cur_w:
                        cur_w.update(state='conflict', error=why)
                    self._event(j, f'merge_{kind}', f"Worker {wid} needs review ({kind}): {why}", wid=wid)
                j['updated'] = now
                self._save()
            self.app.bump()

    def _tool_escalate(self, jid, body):
        wid = body.get('worker')
        if not isinstance(wid, str) or not WORKER_ID_RE.fullmatch(wid):
            raise self.HttpError(400, 'worker id looks like w-1a2b3c4d5e6f')
        note = body.get('text') or ''
        with self.lock:
            j = self._need_job(jid)
            w = self._need_worker(j, wid)
            q = w.get('question') if isinstance(w.get('question'), dict) else {}
            q_text = q.get('text') or note
            if w.get('state') != 'asked' or not q.get('text'):
                raise self.HttpError(409, 'Open the worker chat to check its current question.')
            w['question']['escalated'] = True
            eid = 'q-' + os.urandom(4).hex()
            esc = {'id': eid, 'wid': wid, 'worker_name': w.get('name') or wid, 'question': q_text[:600],
                   'note': str(note)[:400], 'at': self.app.clock(), 'answered': False, 'answer': None}
            j.setdefault('escalated', []).append(esc)
            j['updated'] = self.app.clock()
            self._event(j, 'question_escalated', f"Escalated question from {w['name']} to the user.", wid=wid)
            self._save()
        self.app.bump()
        return {'ok': True, 'escalated': esc}

    def _clean_tasks(self, raw):
        out = []
        for i, item in enumerate(raw):
            if isinstance(item, str) and item.strip():
                out.append({'id': f't{i + 1}', 'title': item.strip()[:200], 'status': 'todo'})
            elif isinstance(item, dict) and str(item.get('title') or '').strip():
                st = item.get('status') if item.get('status') in ('todo', 'in_progress', 'done', 'blocked', 'failed') else 'todo'
                out.append({
                    'id': str(item.get('id') or f't{i + 1}')[:40],
                    'title': str(item['title']).strip()[:200],
                    'status': st,
                    **({k: item[k] for k in ('worker_id', 'branch', 'merged_at', 'note') if item.get(k) is not None}),
                })
        return out

    def _tool_tasks(self, jid, body):
        raw = body.get('tasks')
        if not isinstance(raw, list):
            raise self.HttpError(400, 'tasks must be a list')
        cleaned = self._clean_tasks(raw)
        with self.lock:
            j = self._need_job(jid)
            if j.get('issues') or j.get('fixed_plan'):
                raise self.HttpError(409, 'Keep the task list the person approved.')
            if len({t['id'] for t in cleaned}) != len(cleaned):
                raise self.HttpError(400, 'Give each task a different ID.')
            j['tasks'] = cleaned
            j['updated'] = self.app.clock()
            self._save()
        self.app.bump()
        return {'ok': True, 'tasks': cleaned}

    # ---- polling, worker state tracking, and queue draining
    def _poll_worker(self, jid, wid, snap_by_name=None):
        with self.lock:
            j = self.jobs.get(jid)
            if not j or wid not in (j.get('workers') or {}):
                return
            w = dict(j['workers'][wid])
        if w['state'] in ('queued', 'merging', 'merged', 'failed', 'stopped'):
            return
        machine = w.get('machine')
        if not machine:
            return
        if snap_by_name is None:
            snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
        m_st = snap_by_name.get(machine) or {}
        if not m_st.get('online'):
            return
        # Resolve sid from helper job if still starting
        if not w.get('sid') and w.get('job'):
            try:
                jr = self.app._call(machine, {'verb': 'job', 'master_ticket': True, 'id': w['job']}, timeout=20)
                if jr.get('sid'):
                    with self.lock:
                        cur = self.jobs[jid]['workers'][wid]
                        cur.update(sid=jr['sid'], error=None)
                        if cur['state'] == 'starting':
                            cur['state'] = 'working'
                        self._save()
                    w['sid'] = jr['sid']
                elif jr.get('state') == 'error':
                    with self.lock:
                        cur = self.jobs[jid]['workers'][wid]
                        cur['error'] = jr.get('error') or 'Launch unconfirmed. Check the computer.'
                        self._save()
                    return
            except Exception:
                return
        if not w.get('sid'):
            return
        row = next((s for s in (m_st.get('sessions') or []) if s.get('sid') == w['sid']), None)
        if row is None:
            return
        status = row.get('status')
        now = self.app.clock()
        if status == 'waiting':
            # Only an explicit escalation puts this question on the job row.
            q_text = row.get('needs') or ((row.get('ask') or {}).get('summary') if isinstance(row.get('ask'), dict) else None) or 'Worker is waiting for an answer.'
            q_text = str(q_text)[:600]
            with self.lock:
                j = self.jobs[jid]
                cur = j['workers'][wid]
                prev_q = (cur.get('question') or {}).get('text') if isinstance(cur.get('question'), dict) else None
                if cur['state'] != 'asked' or prev_q != q_text:
                    cur['state'] = 'asked'
                    cur['question'] = {'text': str(q_text)[:600], 'asked_at': now, 'escalated': False, 'answered': False}
                    self._event(j, 'worker_asked', f"Worker {wid} ({cur['name']}) asked: {q_text}", wid=wid)
                    j['updated'] = now
                    self._save()
        elif status == 'busy' and w['state'] in ('asked', 'done', 'conflict'):
            with self.lock:
                cur = self.jobs[jid]['workers'][wid]
                if (cur.get('check') or {}).get('status') != 'checking':
                    cur.pop('check', None)
                cur.update(state='working', started_at=now, report=None, question=None)
                for esc in self.jobs[jid].get('escalated', []):
                    if esc['wid'] == wid:
                        esc['answered'] = True
                self._save()
        elif status == 'idle' and w['state'] in ('starting', 'working'):
            # Worker finished its turn: fetch its report
            rep_text = ''
            try:
                r = self.app._call(machine, {'verb': 'report', 'sid': w['sid']}, timeout=20)
                rep_text = r.get('text') or ''
            except Exception:
                return
            if (status != 'idle' or r.get('open') is not False or not rep_text
                    or not isinstance(r.get('at'), (int, float))
                    or r['at'] + (m_st.get('skew') or 0) < (w.get('started_at') or now)):
                return
            q_line = _extract_question(r.get('end') or rep_text)
            with self.lock:
                j = self.jobs[jid]
                cur = j['workers'][wid]
                if cur.get('state') != w['state'] or cur.get('sid') != w['sid']:
                    return
                if rep_text:
                    cur['report'] = rep_text
                    parts = senttasks_mod.report_parts(rep_text)
                    if parts:
                        cur['report_parts'] = parts
                if q_line:
                    cur['state'] = 'asked'
                    cur['question'] = {'text': q_line, 'asked_at': now, 'escalated': False, 'answered': False}
                    self._event(j, 'worker_asked', f"Worker {wid} ({cur['name']}) asked: {q_line}", wid=wid)
                else:
                    cur['state'] = 'done'
                    if cur.pop('retry_ticket', None):
                        cur.pop('check', None)
                        cur.update(error=None, note=None)
                    cur['done_at'] = now
                    self._event(j, 'worker_done', f"Worker {wid} ({cur['name']}) finished on branch {cur['branch']}.", wid=wid)
                j['updated'] = now
                self._save()

    @serialized
    def _drain_queued(self, jid):
        """Starts queued workers when job is running, limits allow, and a computer has room."""
        while True:
            with self.lock:
                j = self.jobs.get(jid)
                if not j or j['state'] != 'running' or j['master'].get('status') == 'dead':
                    return
                now = self.app.clock()
                self._refresh_usage(j)
                if self._check_hard_limits(j, now):
                    self._save()
                    return
                if self._must_queue(j):
                    return
                queued = next((w for w in (j.get('workers') or {}).values() if w.get('state') == 'queued'), None)
                if queued is None:
                    return
                snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
                picked, why = self._pick_machine(j, queued.get('req_machine') or 'auto', snap_by_name)
                if not picked:
                    queued['note'] = why
                    self._save()
                    return
                queued['machine'] = picked
                queued['state'] = 'starting'
                queued['note'] = None
                wid = queued['id']
                self._save()
            try:
                self._start_worker_now(jid, wid)
            except Exception:
                return

    def after_poll(self):
        """Called after each fleet poll: resolves master/worker SIDs, detects dead masters, routes worker reports and
        questions to the master, tracks usage, enforces limits, and drains queued workers and merges."""
        if not self.poll_lock.acquire(blocking=False):
            return
        try:
            with self.lock:
                jids = [jid for jid, j in self.jobs.items() if j.get('state') not in ENDED_JOB]
            if not jids:
                return
            snap_by_name = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
            for jid in jids:
                try:
                    # Start outside the per-job gate. Otherwise the checker can
                    # lose the race with its own poll on every single refresh.
                    if self._poll_job(jid, snap_by_name):
                        threading.Thread(target=self._background_check, args=(jid, snap_by_name), daemon=True).start()
                except self.HttpError as e:
                    self.log(f'master {jid}: {str(e)[:160]}')
        finally:
            self.poll_lock.release()

    def _deliver_event(self, j):
        # Coalesce events and send a fixed instruction. Worker text stays in the job.
        with self.lock:
            seq, master = j.get('pending_event'), dict(j['master'])
            if not seq or j['state'] != 'running' or master.get('status') != 'idle':
                return
        body = dict(machine=master['machine'], sid=master['sid'], when='idle',
                    id=f"event-{j['id']}-{seq}",
                    text="A worker finished or asked a question. Read workers(do='list'). "
                         "Use escalate for questions that need the person.")
        try:
            result = self.app.message(body, 'master_event', None)
        except self.HttpError:
            return  # Retry on the next poll without blocking merges.
        if result.get('ok'):
            with self.lock:
                if j.get('pending_event') == seq and j['master'].get('sid') == master['sid']:
                    j.pop('pending_event')
                    self._save()

    @serialized
    def _poll_job(self, jid, snap_by_name):
        with self.lock:
            j = self.jobs[jid]
            if j['state'] in ENDED_JOB or j['state'] == 'stopping':
                return
            m = j['master']
            rows = snap_by_name.get(m['machine']) or {}
            self._refresh_usage(j, snap_by_name)
        online = rows.get('online')
        if online and not m.get('sid') and m.get('job') and m.get('status') == 'starting':
            reply = self.app._call(m['machine'], {'verb': 'job', 'master_ticket': True, 'id': m['job']})
            with self.lock:
                if reply.get('sid'):
                    m.update(sid=reply['sid'], status='working')
                elif reply.get('state') == 'error':
                    m.update(error=reply.get('error') or 'Launch unconfirmed. Check the computer.')
                self._save()
        row = next((r for r in rows.get('sessions', []) if r.get('sid') == m.get('sid')), None)
        if online and row:
            with self.lock:
                status = 'dead' if row.get('status') == 'stopped' else row.get('status')
                if status != m.get('status'):
                    m['status'] = status
                    self._save()
            if status != 'dead' and not j.get('grant_hash') and j.get('repo'):
                self._grant(j)
        for wid in list(j['workers']):
            self._poll_worker(jid, wid, snap_by_name)
        if online and row and m.get('status') != 'dead' and j.get('grant_hash'):
            self._deliver_event(j)
            self._drain_queued(jid)
            self._drain_merges(jid)
            return j['state'] == 'running' and self._has_checks(j)

    @serialized
    def action(self, jid, body):
        return self._action(jid, body)

    def _background_check(self, jid, snap):
        try:
            self._advance_checks(jid, snap)
        except Exception as e:
            # Never log command or issue text. The saved ticket remains authoritative.
            self.log(f'master {jid}: check interrupted ({type(e).__name__})')

    @serialized
    def _advance_checks(self, jid, snap):
        j = self.jobs[jid]
        if j['state'] != 'running' or j['master'].get('status') == 'dead':
            return
        for w in [*j['workers'].values(), None]:
            c = w.get('check') if w else j.get('final')
            if c and c['status'] == 'checking':
                try:
                    self._poll_check(j, w, c, snap)
                except self.HttpError:
                    self._record(c, reason='Check the reviewer and its computer. The result is unconfirmed.')
        for w in j['workers'].values():
            if self._ready(w) and not self._must_queue(j) and self._machine_room(j, w['machine'], snap)[0]:
                try:
                    self._begin(j, w)
                except self.HttpError as e:
                    if not w.get('check'):
                        self._record(w, check=dict(status='not checked', reason=str(e)[:240]))
                return
        if self._final_ready(j):
            try:
                self._begin(j, None)
            except self.HttpError as e:
                if not j.get('final'):
                    self._record(j, final=dict(status='not checked', reason=str(e)[:240]))

    # ---- board decoration (#186)
    def mark_escalated(self, machines):
        """Surfaces open escalated worker questions onto their master's row so Needs you counts and notes see them."""
        with self.lock:
            by_master = {}
            for j in self.jobs.values():
                m = j.get('master') or {}
                open_esc = [dict(e) for e in j.get('escalated') or [] if not e.get('answered') and not e.get('cancelled')]
                if m.get('machine') and m.get('sid') and open_esc:
                    by_master[ck(m['machine'], m['sid'])] = open_esc
        if not by_master:
            return
        for m in machines or []:
            for s in m.get('sessions') or []:
                open_esc = by_master.get(ck(m['name'], s.get('sid')))
                if not open_esc:
                    continue
                s['master_escalated'] = open_esc
                if s.get('status') != 'waiting':
                    s['status'] = 'waiting'
                    s['activity'] = 'needs'
                    s['needs'] = f"{open_esc[0]['worker_name']}: {open_esc[0]['question']}"

    def decorate(self, snap):
        """Attaches master_job metadata to each master's row (one row for the whole job), surfaces escalated worker
        questions in Needs you, and includes `master_jobs` summary list on the snapshot."""
        self.mark_escalated(snap.get('machines') or [])
        with self.lock:
            snap_by_name = {m['name']: m for m in snap.get('machines') or []}
            summaries = []
            for j in sorted(self.jobs.values(), key=lambda x: -(x.get('updated') or x.get('created') or 0)):
                self._refresh_usage(j, snap_by_name)
                summaries.append(self._summary(j))
            by_master = {}
            for j in self.jobs.values():
                m = j.get('master') or {}
                if m.get('machine') and m.get('sid'):
                    by_master[ck(m['machine'], m['sid'])] = j
            for m in snap.get('machines') or []:
                for s in m.get('sessions') or []:
                    k = ck(m['name'], s.get('sid'))
                    job = by_master.get(k)
                    if not job:
                        continue
                    s['master_job'] = self._summary(job)
        snap['master_jobs'] = summaries
        feats = snap.setdefault('features', [])
        if MASTER_FEATURE not in feats:
            feats.append(MASTER_FEATURE)

    # ---- views & validation
    def _need_job(self, jid):  # caller holds self.lock
        if not isinstance(jid, str) or not JOB_ID_RE.fullmatch(jid) or jid not in self.jobs:
            raise self.HttpError(404, 'No master job with that id.')
        return self.jobs[jid]

    def _need_worker(self, job, wid):  # caller holds self.lock
        w = (job.get('workers') or {}).get(wid)
        if not w:
            raise self.HttpError(404, 'No worker with that id in this job.')
        return w

    def _worker_view(self, w):
        return {k: w.get(k) for k in (
            'id', 'name', 'task', 'task_id', 'machine', 'agent', 'model', 'account', 'repo_folder',
            'worktree', 'worktree_path', 'branch', 'base_branch', 'sid', 'state', 'question',
            'check', 'mode', 'retries', 'pr', 'claim', 'report', 'report_parts', 'error', 'note', 'usage', 'replaces', 'replaced_by',
            'created', 'started_at', 'done_at',
        ) if w.get(k) is not None or k in ('id', 'name', 'machine', 'agent', 'state', 'branch', 'usage')}

    def _summary(self, j):
        ws = list((j.get('workers') or {}).values())
        tasks = j.get('tasks') or []
        open_esc = [e for e in j.get('escalated') or [] if not e.get('answered') and not e.get('cancelled')]
        return {
            'id': j['id'], 'goal': j['goal'], 'title': j['title'], 'folder': j['folder'],
            'machine': j['machine'], 'label': self.app._label(j['machine']),
            'agent': j['agent'], 'state': j['state'], 'base_branch': j.get('base_branch'),
            'master': dict(j.get('master') or {}),
            'workers_total': len(ws),
            'workers_active': sum(1 for w in ws if w.get('state') in ACTIVE_WORKER),
            'workers_done': sum(1 for w in ws if w.get('state') in ('done', 'merged')),
            'workers_failed': sum(1 for w in ws if w.get('state') in ('failed', 'conflict')),
            'tasks_total': len(tasks),
            'tasks_done': sum(1 for t in tasks if t.get('status') == 'done'),
            'merge_queue_len': sum(1 for m in j.get('merge_queue') or [] if m.get('state') in ('queued', 'merging', 'uncertain')),
            'escalated_questions': open_esc,
            'limits': dict(j.get('limits') or {}),
            'limit_hit': j.get('limit_hit'),
            'usage': dict(j.get('usage') or {}),
            'created': j.get('created'), 'updated': j.get('updated'), 'done_at': j.get('done_at'),
        }

    def _detail(self, j):
        out = self._summary(j)
        out.update(
            check_cmd=j.get('check_cmd'),
            allow_nested=bool(j.get('allow_nested')),
            workers=[self._worker_view(w) for w in (j.get('workers') or {}).values()],
            tasks=self._plan(j), retries=j.get('retries', 2), final={k: v for k, v in j['final'].items() if k != 'pictures'} if j.get('final') else None,
            final_report=checks.final_report(j), check_summary=checks.summary(j), github=j.get('github'), comments=j.get('comments', False),
            merge_queue=list(j.get('merge_queue') or []),
            events=list(j.get('events') or []),
        )
        return out
