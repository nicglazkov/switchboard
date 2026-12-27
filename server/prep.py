"""Get a computer ready for a project by itself (#226).

Reads setup files read-only (package-lock.json, pnpm-lock.yaml, yarn.lock, bun.lock, Cargo.lock, uv.lock,
requirements.txt, mise.toml, .tool-versions, .devcontainer/devcontainer.json, .env.example), shows the exact
project-scoped commands to install, asks a person the first time, reports missing keys/accounts by name only,
and remembers readiness per (machine, folder, plan_hash) so the next chat starts without waiting.

No install ever runs without an explicit person approval (app._by_person(origin) and approved=True) and a matching
plan_hash and exact command list. No tool or chat can approve installs."""
import os
import re
import threading

import durable

PLAN_HASH_RE = re.compile(r'[0-9a-f]{64}')
PREP_FEATURE = 'project_prep'


class Prep:
    def __init__(self, app, cfg_dir, http_error):
        self.app = app
        self.HttpError = http_error
        self.ready_map = {}
        self.mem = durable.Memory(cfg_dir / 'prep_ready.json', self._take)
        self.lock = threading.Lock()
        self._running = set()  # (machine, folder) currently running prep

    def _take(self, data, _status):
        self.ready_map = dict(data) if isinstance(data, dict) else {}

    def _save_ready(self):
        self.mem.save(self.ready_map)
        if os.name != 'nt':
            try:
                os.chmod(self.mem.path, 0o600)
            except OSError:
                pass

    def _ready_key(self, machine, folder):
        return f'{machine}:{folder}'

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

    def _has_feature(self, machine):
        st = self._state(machine)
        return bool(st.get('online') and PREP_FEATURE in (st.get('features') or ()))

    def _machine_online(self, machine):
        st = self._state(machine)
        return bool(st.get('online'))

    def _resolve_folder_and_source(self, machine, folder, project_id):
        """Return (target_folder, fallback_source) where fallback_source is (src_machine, src_label, src_folder)
        if the project has no local copy on `machine` yet but exists on another online computer."""
        if folder:
            return folder, None
        if not project_id or not hasattr(self.app, 'feat'):
            return '', None
        copies = [c for c in self.app.feat.projects.copies(project_id) if c.get('folder')]
        here = next((c for c in copies if c['machine'] == machine), None)
        if here:
            return here['folder'], None
        for c in copies:
            if self._has_feature(c['machine']):
                return '', {'machine': c['machine'], 'label': self._label(c['machine']), 'folder': c['folder']}
        return '', None

    def get(self, query):
        one = lambda k: (query.get(k) or [None])[0]
        return self.plan({
            'machine': one('machine'),
            'folder': one('folder') or '',
            'project': one('project') or '',
        })

    def post(self, body, origin='web'):
        if not isinstance(body, dict):
            raise self.HttpError(400, 'request body must be a JSON object')
        op = body.get('op') or 'plan'
        if op == 'plan':
            return self.plan(body)
        if op == 'run':
            # Only a person in the app/web UI can approve and run installs. Never a tool or chat.
            self.app._by_person(origin)
            return self.run(body)
        raise self.HttpError(400, 'unknown prep action')

    def plan(self, body):
        """Read-only inspection of what a computer needs for a project. Never runs any install."""
        machine = self.app._machine(body.get('machine'))
        folder = body.get('folder') if isinstance(body.get('folder'), str) else ''
        project_id = body.get('project') if isinstance(body.get('project'), str) else ''
        label = self._label(machine)

        if not self._machine_online(machine):
            raise self.HttpError(502, f'{label} is offline right now.')
        if not self._has_feature(machine):
            return {
                'ok': True,
                'supported': False,
                'machine': machine,
                'label': label,
                'folder': folder,
                'setup_files': [],
                'steps': [],
                'skipped_commands': [],
                'missing_tools': [],
                'missing_keys': [],
                'missing_accounts': [],
                'plan_hash': '',
                'ready': False,
                'ready_at': None,
                'needs_approval': False,
                'scope': 'project',
                'note': f'Update Switchboard on {label} to prepare projects automatically.',
            }

        target_folder, copy_src = self._resolve_folder_and_source(machine, folder, project_id)
        inspect_machine = machine
        inspect_folder = target_folder
        if not inspect_folder and copy_src:
            inspect_machine = copy_src['machine']
            inspect_folder = copy_src['folder']
        if not inspect_folder:
            raise self.HttpError(400, 'Choose a project folder to inspect.')

        req = {'verb': 'project_prep_plan', 'folder': inspect_folder}
        need_accounts = body.get('need_accounts')
        if isinstance(need_accounts, list) and all(isinstance(x, str) for x in need_accounts):
            req['need_accounts'] = need_accounts[:16]
        res = self.app._call(inspect_machine, req, timeout=30)
        if not isinstance(res, dict) or not res.get('ok'):
            raise self.HttpError(502, (res or {}).get('error') or f'Could not inspect {inspect_folder} on {label}.')

        plan_hash = res.get('plan_hash') or ''
        ready = bool(res.get('ready')) if not copy_src else False
        ready_at = res.get('ready_at') if not copy_src else None
        if not copy_src and plan_hash:
            with self.lock:
                self.mem.open()
                kept = self.ready_map.get(self._ready_key(machine, inspect_folder))
                if isinstance(kept, dict) and kept.get('plan_hash') == plan_hash:
                    ready = True
                    ready_at = ready_at or kept.get('at')

        steps = res.get('steps') or []
        return {
            'ok': True,
            'supported': True,
            'machine': machine,
            'label': label,
            'folder': inspect_folder,
            'setup_files': res.get('setup_files') or [],
            'steps': steps,
            'skipped_commands': res.get('skipped_commands') or [],
            'missing_tools': res.get('missing_tools') or [],
            'missing_keys': res.get('missing_keys') or [],
            'missing_accounts': res.get('missing_accounts') or [],
            'plan_hash': plan_hash,
            'ready': ready,
            'ready_at': ready_at,
            'needs_approval': (not ready) and bool(steps),
            'needs_copy_from': copy_src,
            'scope': 'project',
            'note': 'These commands can run project scripts and change files outside this folder.',
        }

    def run(self, body):
        """Run ONLY the exact commands the person reviewed and approved for this plan_hash."""
        if body.get('approved') is not True:
            raise self.HttpError(400, 'Explicit approval is required before installing anything.')
        machine = self.app._machine(body.get('machine'))
        folder = body.get('folder')
        if not isinstance(folder, str) or not folder.strip():
            raise self.HttpError(400, 'folder is required')
        plan_hash = body.get('plan_hash')
        if not isinstance(plan_hash, str) or not PLAN_HASH_RE.fullmatch(plan_hash):
            raise self.HttpError(400, 'plan_hash is required')
        approved_commands = body.get('approved_commands')
        if not isinstance(approved_commands, list) or not all(
            isinstance(c, list) and c and all(isinstance(x, str) for x in c) for c in approved_commands
        ):
            raise self.HttpError(400, 'approved_commands must be the exact list of commands shown to you')

        label = self._label(machine)
        if not self._machine_online(machine):
            raise self.HttpError(502, f'{label} is offline right now.')
        if not self._has_feature(machine):
            raise self.HttpError(400, f'Update Switchboard on {label} to prepare projects automatically.')

        rkey = (machine, folder)
        with self.lock:
            if rkey in self._running:
                raise self.HttpError(409, 'Preparation is already running for this folder.')
            self._running.add(rkey)
        try:
            req = {
                'verb': 'project_prep_run',
                'folder': folder,
                'plan_hash': plan_hash,
                'approved_commands': approved_commands,
            }
            if isinstance(body.get('timeout_s'), (int, float)) and not isinstance(body.get('timeout_s'), bool):
                req['timeout_s'] = body['timeout_s']
            res = self.app._call(machine, req, timeout=360)
        finally:
            with self.lock:
                self._running.discard(rkey)

        if not isinstance(res, dict):
            raise self.HttpError(502, f'Unexpected reply from {label}.')
        if res.get('need') == 'replan':
            raise self.HttpError(409, res.get('error') or 'Setup files changed. Review the updated commands first.', {
                'need': 'replan', 'plan': res.get('plan'),
            })
        if not res.get('ok'):
            raise self.HttpError(400, res.get('error') or 'Preparation failed.', {
                'results': res.get('results') or [], 'plan_hash': plan_hash,
            })

        ready_at = res.get('ready_at') or self.app.clock()
        with self.lock:
            if self.mem.open():
                self.ready_map[self._ready_key(machine, folder)] = {
                    'plan_hash': plan_hash,
                    'at': ready_at,
                }
                self._save_ready()
        return {
            'ok': True,
            'machine': machine,
            'label': label,
            'folder': folder,
            'ready': True,
            'ready_at': ready_at,
            'plan_hash': plan_hash,
            'results': res.get('results') or [],
            'missing_keys': res.get('missing_keys') or [],
            'missing_tools': res.get('missing_tools') or [],
            'missing_accounts': res.get('missing_accounts') or [],
        }
