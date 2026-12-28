"""Carry on somewhere else when a computer goes to sleep (#227).

Off by default on every computer until a person turns it on in Settings.
Saves checkpoints ONLY between steps (never mid-step), reusing #224 non-mutating workspace snapshots
(which exclude secrets and never alter a checkout). Continuing elsewhere creates an isolated copy and
warns that the sleeping computer may have newer work. When the sleeping computer wakes, BOTH copies
are kept and pushing/deploying is blocked on both until the person chooses which copy to keep.
Automatic failover runs ONLY when BOTH the computer's sleep setting AND the chat's safe_to_repeat
flag were explicitly turned on by a person."""
import json
import os
import posixpath
import re
import threading
import time
from pathlib import Path

import durable

SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
FORK_ID_RE = re.compile(r'f-[0-9a-f]{12}')
SNAP_ID_RE = re.compile(r'[a-zA-Z0-9_-]{4,64}')
CHECKPOINT_BATCH = 2
MAX_NOTE_LEN = 1200
ASLEEP_AFTER = 180  # seconds a computer must be out of reach before a chat carries on by itself: a short drop isn't sleep
TRY_AGAIN = 600  # seconds before a checkpoint that failed is tried again

_PUSH_DEPLOY_PATTERNS = (
    re.compile(r'\bgit(?:\.exe)?\s+(?:[^;&|\n]*?\s+)?push\b', re.I),
    re.compile(r'\bgh\s+pr\s+(create|merge|ready)\b', re.I),
    re.compile(r'\bgh\s+release\s+create\b', re.I),
    re.compile(r'\b(npm|pnpm|yarn|cargo|poetry)\s+publish\b', re.I),
    re.compile(r'\btwine\s+upload\b', re.I),
    re.compile(r'\bdocker\s+push\b', re.I),
    re.compile(r'\b(fly|flyctl|wrangler|netlify|vercel|firebase|railway|heroku)\s+deploy\b', re.I),
    re.compile(r'\bvercel\s+--prod\b', re.I),
    re.compile(r'\bkubectl\s+apply\b', re.I),
    re.compile(r'\bterraform\s+apply\b', re.I),
)


def is_push_or_deploy_command(command):
    """True when a command pushes commits/branches/releases or deploys."""
    if isinstance(command, list):
        text = ' '.join(str(x) for x in command)
    elif isinstance(command, str):
        text = command
    else:
        return False
    return any(p.search(text) for p in _PUSH_DEPLOY_PATTERNS)


def _blank_store():
    return {
        'enabled_machines': {},
        'safe_to_repeat': {},
        'checkpoints': {},
        'forks': {},
        'auto_tried': {},  # chat: the checkpoint it carried on from by itself. Once for each, also when the answer was lost
    }


class Failover:
    is_push_or_deploy_command = staticmethod(is_push_or_deploy_command)

    def __init__(self, app, cfg_dir, http_error):
        self.app = app
        self.cfg_dir = cfg_dir
        # Copies of work, not settings: beside the server's other state, which an uninstall takes along.
        self.ckpt_dir = Path(getattr(app, 'state_dir', None) or cfg_dir) / 'checkpoints'
        self.HttpError = http_error
        self.data = _blank_store()
        self.mem = durable.Memory(cfg_dir / 'failover.json', self._take)
        self.lock = threading.Lock()
        self.polling = threading.Lock()  # one round at a time: a slow computer makes a round longer than a poll
        self.away = {}  # machine: when this server first missed it
        self.failed = {}  # chat: when its checkpoint last failed
        self.saving = set()
        self.moving = set()  # chats being carried on right now

    def _take(self, raw, _status):
        base = _blank_store()
        if isinstance(raw, dict):
            for k in base:
                if isinstance(raw.get(k), dict):
                    base[k] = dict(raw[k])
        self.data = base

    def _save(self):
        self.mem.save(self.data)
        if os.name != 'nt':
            try:
                os.chmod(self.mem.path, 0o600)
            except OSError:
                pass

    def _label(self, machine):
        if hasattr(self.app, '_label'):
            return self.app._label(machine)
        cfg = (getattr(self.app.fleet, 'machines', None) or {}).get(machine) or {}
        return cfg.get('label') or machine

    def _state(self, machine):
        st = getattr(self.app.fleet, 'state', None)
        if isinstance(st, dict):
            return st.get(machine) or {}
        return {}

    def _online(self, machine):
        return bool(self._state(machine).get('online'))

    def _asleep(self, machine):
        if self._state(machine).get('online') is not False:
            return False
        fleet = self.app.fleet
        cfg = fleet.machines.get(machine)
        if not cfg:
            return False
        # A failed RPC may mean the hub itself is away, even while the original chat runs.
        if str(cfg.get('target')).startswith('node:'):
            return time.monotonic() < fleet.node_offline.get(machine, float('-inf'))
        return True

    def _has_snap(self, machine):
        st = self._state(machine)
        return bool(st.get('online') and 'workspace_snap' in (st.get('features') or ()))

    def _session_row(self, machine, sid):
        for s in self._state(machine).get('sessions') or ():
            if isinstance(s, dict) and s.get('sid') == sid:
                return s
        return None

    def _is_mid_step(self, machine, sid, row=None):
        """True if the chat is currently running a turn or waiting mid-step. Never checkpoint mid-step."""
        s = row if row is not None else self._session_row(machine, sid)
        if not s:
            return False
        if s.get('status') in ('busy', 'waiting') or s.get('working') is True:
            return True
        if s.get('ask') or s.get('asks') or s.get('needs') or s.get('waiting'):
            return True
        if hasattr(self.app, 'busy'):
            try:
                b = self.app.busy(machine, sid)
                if not isinstance(b, dict) or b.get('live') is not False or b.get('unknown') or b.get('status') == 'waiting':
                    return True
            except Exception:
                # "Can't tell" is never "idle": treat unknown busy state as mid-step.
                return True
        return False

    def _key(self, machine, sid):
        return f'{machine}:{sid}'

    def _write_payload(self, snap_id, payload):
        self.ckpt_dir.mkdir(parents=True, exist_ok=True)
        if os.name != 'nt':
            try:
                os.chmod(self.ckpt_dir, 0o700)
            except OSError:
                pass
        p = self.ckpt_dir / f'{snap_id}.json'
        durable.put(p, json.dumps(payload), mode=0o600, force=True)
        return p.name

    def _read_payload(self, snap_id):
        if not isinstance(snap_id, str) or not SNAP_ID_RE.fullmatch(snap_id):
            return None
        p = self.ckpt_dir / f'{snap_id}.json'
        if not p.is_file() or p.is_symlink():
            return None
        try:
            d = json.loads(p.read_text(encoding='utf-8'))
            return d if isinstance(d, dict) else None
        except (OSError, ValueError):
            return None

    # ---------------------------------------------------------------- Public read / decorate
    def summary(self):
        with self.lock:
            self.mem.open()
            ckpts = []
            for k, c in sorted(self.data['checkpoints'].items()):
                if not isinstance(c, dict):
                    continue
                ckpts.append({
                    'key': k,
                    'machine': c.get('machine') or '',
                    'sid': c.get('sid') or '',
                    'folder': c.get('folder') or '',
                    'project': c.get('project') or '',
                    'title': c.get('title') or '',
                    'at': c.get('at') or 0.0,
                    'branch': c.get('branch') or '',
                    'file_count': c.get('file_count') or 0,
                    'excluded_secrets': list(c.get('excluded_secrets') or ()),
                    'note': c.get('note') or '',
                    'progress': c.get('progress') or '',
                    'safe_to_repeat': bool(self.data['safe_to_repeat'].get(k)),
                })
            forks = [dict(f) for f in self.data['forks'].values() if isinstance(f, dict)]
            forks.sort(key=lambda x: x.get('created_at') or 0.0, reverse=True)
            return {
                'enabled_machines': {k: bool(v) for k, v in self.data['enabled_machines'].items() if v},
                'safe_to_repeat': sorted(k for k, v in self.data['safe_to_repeat'].items() if v),
                'checkpoints': ckpts,
                'forks': forks,
            }

    def decorate(self, snap):
        snap['failover'] = self.summary()

    def get(self, _query=None):
        return dict(self.summary(), ok=True)

    # ---------------------------------------------------------------- Settings & safe_to_repeat (person-only)
    def post(self, body, origin='web'):
        if not isinstance(body, dict):
            raise self.HttpError(400, 'request body must be a JSON object')
        op = body.get('op')
        if op == 'setting':
            self.app._by_person(origin)
            return self.set_machine(body)
        if op == 'mark_safe':
            self.app._by_person(origin)
            return self.mark_safe(body)
        if op == 'checkpoint':
            self.app._by_person(origin)
            machine = self.app._machine(body.get('machine'))
            sid = body.get('sid')
            if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                raise self.HttpError(400, 'bad session id')
            return self.checkpoint(machine, sid, explicit=True)
        if op == 'carry_on':
            self.app._by_person(origin)
            return self.carry_on(body, origin=origin, auto=False)
        if op == 'resolve':
            self.app._by_person(origin)
            return self.resolve(body)
        raise self.HttpError(400, 'unknown failover action')

    def set_machine(self, body):
        machine = self.app._machine(body.get('machine'))
        enabled = body.get('enabled')
        if not isinstance(enabled, bool):
            raise self.HttpError(400, 'enabled must be true or false')
        with self.lock:
            self.mem.need()
            with self.mem.change(lambda: self.data):
                if enabled:
                    self.data['enabled_machines'][machine] = True
                else:
                    self.data['enabled_machines'].pop(machine, None)
                    self.away.pop(machine, None)
        if hasattr(self.app, 'bump'):
            self.app.bump()
        return {'ok': True, 'machine': machine, 'enabled': enabled}

    def mark_safe(self, body):
        machine = self.app._machine(body.get('machine'))
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        safe = body.get('safe')
        if not isinstance(safe, bool):
            raise self.HttpError(400, 'safe must be true or false')
        key = self._key(machine, sid)
        with self.lock:
            self.mem.need()
            with self.mem.change(lambda: self.data):
                if safe:
                    self.data['safe_to_repeat'][key] = True
                else:
                    self.data['safe_to_repeat'].pop(key, None)
        if hasattr(self.app, 'bump'):
            self.app.bump()
        return {'ok': True, 'key': key, 'safe_to_repeat': safe}

    # ---------------------------------------------------------------- Between-steps checkpointing
    def checkpoint(self, machine, sid, explicit=False):
        key = self._key(machine, sid)
        with self.lock:
            if key in self.moving or key in self.saving:
                raise self.HttpError(409, 'This chat is already being saved or copied.')
            self.saving.add(key)
        try:
            return self._checkpoint(machine, sid, explicit)
        finally:
            with self.lock:
                self.saving.discard(key)

    def _checkpoint(self, machine, sid, explicit):
        """Save a non-mutating checkpoint (files via #224 snapshot + note + progress) ONLY between steps."""
        label = self._label(machine)
        if not self._online(machine):
            if explicit:
                raise self.HttpError(409, f'{label} is offline right now.')
            return {'ok': False, 'skipped': 'offline'}
        if not self._has_snap(machine):
            if explicit:
                raise self.HttpError(409, f'Update Switchboard on {label} to save checkpoints.')
            return {'ok': False, 'skipped': 'no_feature'}
        row = dict(self._session_row(machine, sid) or {})
        if not row:
            if explicit:
                raise self.HttpError(404, "Switchboard hasn't seen that chat.")
            return {'ok': False, 'skipped': 'missing'}
        if self._is_mid_step(machine, sid, row=row):
            if explicit:
                raise self.HttpError(409, 'This chat is in the middle of a step. Wait until the reply finishes before saving a checkpoint.')
            return {'ok': False, 'skipped': 'mid_step'}

        folder = row.get('folder') or ''
        snap_req = {'verb': 'ws_snapshot', 'sid': sid}
        if folder:
            snap_req['folder'] = folder
        snap = self.app._call(machine, snap_req, timeout=45)
        if not isinstance(snap, dict) or not snap.get('ok'):
            if explicit:
                raise self.HttpError(502, (snap or {}).get('error') or f'Could not snapshot {label}.')
            return {'ok': False, 'skipped': 'snapshot_failed'}

        # Best-effort concise note/progress from helper summary (never fails checkpoint if unavailable)
        note = ''
        try:
            sm = self.app._call(machine, {'verb': 'summary', 'sid': sid}, timeout=10)
            if isinstance(sm, dict) and isinstance(sm.get('summary'), str):
                note = sm['summary'].strip()[:MAX_NOTE_LEN]
        except Exception:
            pass
        title = (row.get('title') or '').strip()[:200]
        progress = (row.get('last_say') or row.get('status') or 'Idle after last reply')
        if isinstance(progress, str):
            progress = progress.strip()[:300]
        else:
            progress = 'Idle after last reply'
        if not note:
            note = title or progress

        current = self._session_row(machine, sid)
        if not current or current != row or self._is_mid_step(machine, sid, current):
            if explicit:
                raise self.HttpError(409, 'The chat changed. Wait for the reply to finish and save again.')
            return {'ok': False, 'skipped': 'changed'}
        now = self.app.clock()
        snap_id = 'ck-' + os.urandom(6).hex()
        payload = {
            'snap_id': snap_id,
            'machine': machine,
            'sid': sid,
            'folder': folder,
            'snapshot': snap,
        }

        project_id = row.get('project') or ''
        if not project_id and hasattr(self.app, 'feat') and getattr(self.app.feat, 'projects', None) and folder:
            try:
                project_id = self.app.feat.projects.project_of(machine, folder) or ''
            except Exception:
                project_id = ''

        key = self._key(machine, sid)
        meta = {
            'machine': machine,
            'sid': sid,
            'folder': folder,
            'project': project_id,
            'title': title,
            'agent': row.get('agent') or 'claude',
            'at': now,
            'active_seen': max(row.get('active') or 0, row.get('mtime') or 0),
            'snap_id': snap_id,
            'head': snap.get('head') or '',
            'branch': snap.get('branch') or '',
            'file_count': snap.get('file_count') or len((snap.get('manifest') or {}).get('files') or {}),
            'excluded_secrets': list(snap.get('excluded_secrets') or ()),
            'note': note,
            'progress': progress,
        }
        self._write_payload(snap_id, payload)
        try:
            with self.lock:
                self.mem.need()
                old = self.data['checkpoints'].get(key)
                with self.mem.change(lambda: self.data):
                    self.data['checkpoints'][key] = meta
        except durable.Unsure:
            raise
        except Exception:
            try:
                (self.ckpt_dir / f'{snap_id}.json').unlink(missing_ok=True)
            except OSError:
                pass
            raise
        with self.lock:
            self.failed.pop(key, None)
            old_id = old.get('snap_id') if isinstance(old, dict) else None
            if isinstance(old_id, str) and SNAP_ID_RE.fullmatch(old_id) and old_id != snap_id and not self._snap_used_by_fork(old_id):
                try:
                    (self.ckpt_dir / f'{old_id}.json').unlink(missing_ok=True)
                except OSError:
                    pass
        return {'ok': True, 'checkpoint': meta}

    def _snap_used_by_fork(self, snap_id):
        return any(
            isinstance(f, dict) and f.get('state') != 'resolved' and f.get('snap_id') == snap_id
            for f in self.data['forks'].values()
        )

    # ---------------------------------------------------------------- Carry on elsewhere
    def _pick_destination(self, orig_machine, ckpt, requested_dst=None):
        def ready(m):
            return self._has_snap(m) and 'start_id' in (self._state(m).get('features') or ())

        if requested_dst:
            dst = self.app._machine(requested_dst)
            if dst == orig_machine:
                raise self.HttpError(400, 'Choose a different computer to carry on.')
            if not self._has_snap(dst):
                raise self.HttpError(409, f'{self._label(dst)} is offline or needs an update to carry on.')
            return dst, self._resolve_dst_folder(dst, ckpt)

        # Prefer an online computer that already has a copy of the same project
        project_id = ckpt.get('project') or ''
        candidates = []
        if project_id and hasattr(self.app, 'feat') and getattr(self.app.feat, 'projects', None):
            try:
                for copy in self.app.feat.projects.copies(project_id):
                    m = copy.get('machine')
                    if m and m != orig_machine and ready(m):
                        candidates.append((m, copy.get('folder') or ''))
            except Exception:
                pass
        if not candidates:
            for m in (getattr(self.app.fleet, 'machines', None) or {}):
                if m != orig_machine and ready(m):
                    candidates.append((m, ckpt.get('folder') or ''))
        if not candidates:
            return None, ''
        return candidates[0]

    def _resolve_dst_folder(self, dst, ckpt, explicit_folder=''):
        if explicit_folder:
            return explicit_folder
        project_id = ckpt.get('project') or ''
        if project_id and hasattr(self.app, 'feat') and getattr(self.app.feat, 'projects', None):
            try:
                for copy in self.app.feat.projects.copies(project_id):
                    if copy.get('machine') == dst and copy.get('folder'):
                        return copy['folder']
            except Exception:
                pass
        return ckpt.get('folder') or ''

    def _unresolved_fork_for(self, machine, sid):
        for f in self.data['forks'].values():
            if not isinstance(f, dict) or f.get('state') == 'resolved':
                continue
            if (f.get('orig_machine') == machine and f.get('orig_sid') == sid) or (
                f.get('dst_machine') == machine and f.get('dst_sid') == sid
            ):
                return f
        return None

    def carry_on(self, body, origin='web', auto=False):
        """Materialize a saved checkpoint into a separate isolated worktree on another computer and start a copy."""
        orig = self.app._machine(body.get('machine'))
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        key = self._key(orig, sid)
        with self.lock:
            if key in self.moving or key in self.saving:
                if auto:
                    return {'ok': False, 'skipped': 'moving'}
                raise self.HttpError(409, 'This chat is already being carried on.')
            self.moving.add(key)
        try:
            return self._carry_on(body, orig, sid, key, auto)
        finally:
            with self.lock:
                self.moving.discard(key)

    def _carry_on(self, body, orig, sid, key, auto):
        with self.lock:
            self.mem.need()  # the copy is written down below: without that, both could push
            if auto:
                # Auto failover runs ONLY when BOTH the computer setting AND the chat's safe_to_repeat are on!
                if not self.data['enabled_machines'].get(orig) or not self.data['safe_to_repeat'].get(key):
                    return {'ok': False, 'skipped': 'not_allowed'}
            existing = self._unresolved_fork_for(orig, sid)
            if existing:
                if existing.get('state') == 'starting':
                    raise self.HttpError(409, 'The copy may have started. Check the destination before choosing which copy to keep.')
                return {'ok': True, 'again': True, 'fork': dict(existing)}
            ckpt = self.data['checkpoints'].get(key)
            ckpt = dict(ckpt) if isinstance(ckpt, dict) else None

        if not ckpt:
            if auto:
                return {'ok': False, 'skipped': 'no_checkpoint'}
            raise self.HttpError(409, 'No saved checkpoint for this chat yet.')

        # Two computers never run the same chat at once.
        if self._online(orig) and (not self._session_row(orig, sid) or self._is_mid_step(orig, sid)):
            if auto:
                return {'ok': False, 'skipped': 'running_on_origin'}
            raise self.HttpError(409, f'{self._label(orig)} is online and this chat is still running there.')

        dst, dst_folder = self._pick_destination(orig, ckpt, body.get('to'))
        if body.get('folder') and isinstance(body.get('folder'), str):
            dst_folder = body['folder'].strip()
        if dst and 'start_id' not in (self._state(dst).get('features') or ()):
            raise self.HttpError(409, 'Update Switchboard on the destination before carrying on.')
        if not dst:
            if auto:
                return {'ok': False, 'skipped': 'no_destination'}
            raise self.HttpError(409, 'No other online computer is available to carry on.')

        payload = self._read_payload(ckpt.get('snap_id'))
        if not payload or not isinstance(payload.get('snapshot'), dict):
            if auto:
                return {'ok': False, 'skipped': 'missing_payload'}
            raise self.HttpError(409, 'The saved checkpoint file is no longer available.')

        snap = payload['snapshot']
        if not re.fullmatch(r's-[0-9a-f]{12}', snap.get('snap_id') or '') or not snap.get('manifest'):
            raise self.HttpError(409, 'Save a new checkpoint before copying this chat.')
        if self.push_blocked_reason(orig, sid=sid, folder=ckpt.get('folder')):
            raise self.HttpError(409, 'Carry on from the copy you chose to keep.')
        with self.lock:
            self.mem.need()
            if self.data['auto_tried'].get(key) == ckpt['snap_id']:
                if auto:
                    return {'ok': False, 'skipped': 'tried'}
                raise self.HttpError(409, 'This checkpoint was already used. Check the destination or save a new checkpoint.')
            if auto:
                if not self._asleep(orig) or not self.data['enabled_machines'].get(orig) or not self.data['safe_to_repeat'].get(key):
                    return {'ok': False, 'skipped': 'cancelled'}
                with self.mem.change(lambda: self.data):
                    self.data['auto_tried'][key] = ckpt['snap_id']
        apply_req = {
            'verb': 'ws_apply',
            'folder': dst_folder,
            'snap_id': snap['snap_id'],
            'bundle_b64': snap.get('bundle_b64') or '',
            'repo': snap.get('repo') or {},
            'manifest': snap['manifest'],
            'ignored_b64': snap.get('ignored_b64') or '',
            'unborn': bool(snap.get('unborn')),
            'detached': bool(snap.get('detached')),
            'head': snap.get('head') or '',
            'branch': snap.get('branch') or '',
        }
        applied = self.app._call(dst, apply_req, timeout=60)
        if not isinstance(applied, dict) or not applied.get('ok'):
            if auto:
                return {'ok': False, 'skipped': 'apply_failed'}
            raise self.HttpError(502, (applied or {}).get('error') or f'Could not create isolated copy on {self._label(dst)}.')

        worktree_folder = applied.get('folder')
        if worktree_folder != 'snap:' + snap['snap_id']:
            raise self.HttpError(409, 'Could not verify the isolated folder. No chat was started.')
        orig_label = self._label(orig)
        dst_label = self._label(dst)
        warning = (
            f'{orig_label} may have newer work since this checkpoint. '
            'Pushing and deploying stay paused on both copies until you choose which copy to keep.'
        )
        prompt = (
            f'Carrying on from a checkpoint of {orig_label}. '
            f'{orig_label} was asleep and may have newer work not in this isolated copy ({worktree_folder}). '
            'Do not push or deploy until the owner picks which copy to keep.\n\n'
            f'Last progress: {ckpt.get("progress") or ""}\n'
            f'Note: {ckpt.get("note") or ""}'
        ).strip()

        start_req = {
            'verb': 'start', 'job': os.urandom(6).hex(),
            'folder': worktree_folder,
            'prompt': prompt,
            'agent': ckpt.get('agent') or 'claude',
        }
        now = self.app.clock()
        orig_online = self._online(orig)
        fork_id = 'f-' + os.urandom(6).hex()
        fork = {
            'id': fork_id,
            'orig_machine': orig,
            'orig_label': orig_label,
            'orig_sid': sid,
            'orig_folder': ckpt.get('folder') or '',
            'dst_machine': dst,
            'dst_label': dst_label,
            'dst_sid': '', 'job': start_req['job'],
            'dst_folder': worktree_folder,
            'snap_id': ckpt['snap_id'],
            'checkpoint_at': ckpt.get('at') or 0.0,
            'created_at': now,
            'woke_at': now if orig_online else None,
            'orig_woke': bool(orig_online),
            'state': 'starting',
            'push_blocked_orig': True,
            'push_blocked_dst': True,
            'warning': warning,
            'resolution': None,
            'auto': bool(auto),
        }
        saved = False
        try:
            if self._online(orig) and (not self._session_row(orig, sid) or self._is_mid_step(orig, sid)):
                raise self.HttpError(409, 'The original chat may be working. Check it before carrying on.')
            with self.lock:
                self.mem.need()
                if auto and (not self._asleep(orig) or not self.data['enabled_machines'].get(orig)
                             or not self.data['safe_to_repeat'].get(key)):
                    return {'ok': False, 'skipped': 'cancelled'}
                with self.mem.change(lambda: self.data):
                    self.data['auto_tried'][key] = ckpt['snap_id']
                    self.data['forks'][fork_id] = fork
                saved = True
        finally:
            if not saved:
                try:
                    self.app._call(dst, {'verb': 'ws_drop', 'snap_id': snap['snap_id']}, timeout=20)
                except Exception:
                    pass
        # A lost answer leaves both copies protected across a restart.
        started = self.app._call(dst, start_req, timeout=45)
        if started.get('job') != fork['job']:
            raise self.HttpError(502, f'Check {dst_label}. The copy may have started.')
        fork = self._check_start(fork)
        if hasattr(self.app, 'bump'):
            self.app.bump()
        return {'ok': True, 'again': False, 'fork': dict(fork)}

    def _check_start(self, fork):
        try:
            result = self.app._call(fork['dst_machine'], {'verb': 'job', 'id': fork['job']}, timeout=10)
        except Exception as e:
            if not isinstance(e, self.HttpError) or e.code != 400 or 'unknown job' not in str(e).lower():
                return fork
            # Claim the unused ticket before resolving. A delayed request can then never start.
            try:
                result = self.app._call(fork['dst_machine'], {'verb': 'job', 'id': fork['job'], 'drop': True}, timeout=10)
            except Exception as dropped:
                if not isinstance(dropped, self.HttpError) or dropped.code != 400 or 'unknown job' not in str(dropped).lower():
                    return fork
                result = {'state': 'error'}
        if result.get('state') not in ('done', 'error'):
            return fork
        with self.lock:
            self.mem.need()
            current = self.data['forks'][fork['id']]
            if current.get('state') != 'starting':
                return current
            if result.get('sid'):
                fork = dict(current, dst_sid=result['sid'], state='diverged' if current['orig_woke'] else 'active')
            else:
                fork = dict(current, state='diverged', warning='Check the copy. Switchboard could not confirm the start.')
            self.data['forks'][fork['id']] = fork
            self._save()
            return fork

    # ---------------------------------------------------------------- Wake handling & push guard
    def push_blocked_reason(self, machine, sid=None, folder=None):
        """Return a plain reason if pushing/deploying from this copy is blocked, else None.
        Two copies NEVER both push or deploy."""
        def inside(root):
            if not folder or not root:
                return False
            def canonical(p):
                return posixpath.normpath(str(p).replace(chr(92), '/')).casefold()
            base, target = canonical(root), canonical(folder)
            return target == base or target.startswith(base.rstrip('/') + '/')

        if sid and not folder:
            folder = (self._session_row(machine, sid) or {}).get('folder')
        with self.lock:
            self.mem.need()
            for f in self.data['forks'].values():
                if not isinstance(f, dict):
                    continue
                is_orig = (
                    f.get('orig_machine') == machine
                    and (
                        (sid and f.get('orig_sid') == sid)
                        or inside(f.get('orig_folder'))
                    )
                )
                is_dst = (
                    f.get('dst_machine') == machine
                    and (
                        (sid and f.get('dst_sid') == sid)
                        or inside(f.get('dst_folder'))
                    )
                )
                if is_orig and (f.get('state') != 'resolved' or f.get('push_blocked_orig') is not False):
                    if f.get('state') != 'resolved':
                        return (
                            f'This chat also ran on {f.get("dst_label")} while {f.get("orig_label")} was asleep. '
                            'Choose which copy to keep before pushing or deploying.'
                        )
                    return f'Pushing from this copy on {f.get("orig_label")} is paused because you chose the copy on {f.get("dst_label")}.'
                if is_dst and (f.get('state') != 'resolved' or f.get('push_blocked_dst') is not False):
                    if f.get('state') != 'resolved':
                        return (
                            f'This copy carried on while {f.get("orig_label")} was asleep. '
                            'Choose which copy to keep before pushing or deploying.'
                        )
                    return f'Pushing from this copy on {f.get("dst_label")} is paused because you chose the original copy on {f.get("orig_label")}.'
        return None

    def resolve(self, body):
        """Person chooses which copy to keep after wake: keep_moved, keep_original, or keep_both.
        Never deletes uncommitted work on either computer, and never lets both copies push."""
        fork_id = body.get('fork_id')
        if not isinstance(fork_id, str) or not FORK_ID_RE.fullmatch(fork_id):
            raise self.HttpError(400, 'bad fork_id')
        choice = body.get('choice')
        if choice not in ('keep_moved', 'keep_original', 'keep_both'):
            raise self.HttpError(400, 'choice must be keep_moved, keep_original, or keep_both')
        raw_primary = body.get('primary')
        if raw_primary is not None and raw_primary not in ('moved', 'original'):
            raise self.HttpError(400, 'primary must be moved or original')
        primary = raw_primary or 'moved'

        with self.lock:
            self.mem.need()
            fork = self.data['forks'].get(fork_id)
            if not isinstance(fork, dict):
                raise self.HttpError(404, 'No such failover copy.')
            if fork.get('state') == 'starting':
                raise self.HttpError(409, 'The copy may still be starting. Check the destination and try again.')
            if self._key(fork['orig_machine'], fork['orig_sid']) in self.moving:
                raise self.HttpError(409, 'Wait for the copy to finish starting.')
            fork = dict(fork)
            fork['state'] = 'resolved'
            fork['resolution'] = choice
            fork['resolved_at'] = self.app.clock()
            if choice == 'keep_moved':
                fork['push_blocked_dst'] = False
                fork['push_blocked_orig'] = True
            elif choice == 'keep_original':
                fork['push_blocked_orig'] = False
                fork['push_blocked_dst'] = True
            else:
                # Keep both on disk, but ONLY one primary copy may push/deploy so they never collide.
                fork['primary'] = primary
                fork['push_blocked_dst'] = (primary != 'moved')
                fork['push_blocked_orig'] = (primary != 'original')
            with self.mem.change(lambda: self.data):
                self.data['forks'][fork_id] = fork
            old = fork.get('snap_id')
            if (isinstance(old, str) and SNAP_ID_RE.fullmatch(old) and not self._snap_used_by_fork(old)
                    and not any(c.get('snap_id') == old for c in self.data['checkpoints'].values() if isinstance(c, dict))):
                try:
                    (self.ckpt_dir / f'{old}.json').unlink(missing_ok=True)
                except OSError:
                    pass
        if hasattr(self.app, 'bump'):
            self.app.bump()
        return {'ok': True, 'fork': dict(fork)}

    # ---------------------------------------------------------------- Poller hook
    def after_poll(self):
        """1. Detect sleeping computers waking up -> mark forks diverged (both copies kept, push blocked).
        2. Save between-steps checkpoints on computers with failover enabled.
        3. Auto-carry ONLY chats where BOTH machine failover AND chat safe_to_repeat are enabled."""
        if not self.polling.acquire(blocking=False):
            return
        try:
            self._round()
        finally:
            self.polling.release()

    def _round(self):
        with self.lock:
            if not self.mem.open():
                return
            changed = False
            now = self.app.clock()
            for m in self.data['enabled_machines']:
                if not self._asleep(m):
                    self.away.pop(m, None)
                else:
                    self.away.setdefault(m, now)
            # 1. Wake detection
            for fid, f in list(self.data['forks'].items()):
                if not isinstance(f, dict) or f.get('state') not in ('active', 'starting') or f.get('orig_woke'):
                    continue
                if self._online(f.get('orig_machine')):
                    f = dict(f)
                    f['orig_woke'] = True
                    f['woke_at'] = now
                    if f['state'] == 'active':
                        f['state'] = 'diverged'
                    f['push_blocked_orig'] = True
                    f['push_blocked_dst'] = True
                    self.data['forks'][fid] = f
                    changed = True
            if changed or self.mem.dirty:
                self._save()
                if hasattr(self.app, 'bump'):
                    self.app.bump()

            enabled = [m for m, on in self.data['enabled_machines'].items() if on]
            safe_keys = [k for k, on in self.data['safe_to_repeat'].items() if on]
            known_ckpts = dict(self.data['checkpoints'])
            tried = dict(self.data['auto_tried'])

            pending = [f for f in self.data['forks'].values()
                       if isinstance(f, dict) and f.get('state') == 'starting' and f.get('job')]
        for fork in pending:
            if self._online(fork['dst_machine']) and self._check_start(fork) != fork and hasattr(self.app, 'bump'):
                self.app.bump()

        # 2. Between-steps checkpoints for online enabled machines
        taken = 0
        for m in enabled:
            if taken >= CHECKPOINT_BATCH:
                break
            if not self._has_snap(m):
                continue
            for s in self._state(m).get('sessions') or ():
                if taken >= CHECKPOINT_BATCH:
                    break
                if not isinstance(s, dict):
                    continue
                sid = s.get('sid')
                if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                    continue
                if s.get('working') or s.get('status') in ('busy', 'waiting'):
                    continue
                key = self._key(m, sid)
                act = max(s.get('active') or 0, s.get('mtime') or 0)
                prev = known_ckpts.get(key)
                progress = s.get('last_say')
                progress = progress.strip()[:300] if isinstance(progress, str) else ''
                if prev and act <= (prev.get('active_seen') or 0) and (
                        not progress or progress == prev.get('progress')):
                    continue
                attempt = (act, progress)
                failed_at, failed_turn = self.failed.get(key, (-TRY_AGAIN, None))
                if failed_turn == attempt and now - failed_at < TRY_AGAIN:
                    continue
                taken += 1  # one that fails counts too: it took as long
                try:
                    ok = self.checkpoint(m, sid, explicit=False).get('ok')
                except Exception:
                    ok = False
                if ok:
                    self.failed.pop(key, None)
                else:
                    self.failed[key] = (now, attempt)

        # 3. Auto carry-on when an enabled computer sleeps AND a specific chat is marked safe_to_repeat
        for key in safe_keys:
            if ':' not in key:
                continue
            m, sid = key.split(':', 1)
            if m not in enabled or not self._asleep(m) or now - self.away.get(m, now) < ASLEEP_AFTER:
                continue
            if key in self.failed or key not in known_ckpts or tried.get(key) == known_ckpts[key].get('snap_id'):
                continue
            try:
                self.carry_on({'machine': m, 'sid': sid}, origin='auto', auto=True)
            except Exception as e:  # one chat's trouble never keeps the others from carrying on
                print(f'failover: a chat could not carry on: {type(e).__name__}', flush=True)
