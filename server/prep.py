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
import workspace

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
        available = [c for c in copies if self._has_feature(c['machine'])]
        for c in available:
            if all({'workspace_snap', 'prep_copy'}.issubset(self._state(name).get('features') or ())
                   for name in (machine, c['machine'])):
                return '', {'machine': c['machine'], 'label': self._label(c['machine']), 'folder': c['folder']}
        if available:
            raise self.HttpError(409, 'Update Switchboard on both computers before copying this project.')
        return '', None

    def get(self, query):
        one = lambda k: (query.get(k) or [None])[0]
        return self.plan({
            'machine': one('machine'),
            'folder': one('folder') or '',
            'project': one('project') or '',
            'need_accounts': query.get('need_accounts', []),
        })

    def post(self, body, origin='web'):
        if not isinstance(body, dict):
            raise self.HttpError(400, 'request body must be a JSON object')
        op = body.get('op') or 'plan'
        if op == 'hint':
            machine = self.app._machine(body.get('machine'))
            folder = body.get('folder')
            if not isinstance(folder, str) or not folder or not self._machine_online(machine) or (
                    'prep_names' not in (self._state(machine).get('features') or [])):
                raise self.HttpError(409, 'Choose a folder on an online computer with an updated helper.')
            reply = self.app._call(machine, {'verb': 'project_prep_names', 'folder': folder}, timeout=5)
            keys = reply.get('missing_keys') if isinstance(reply, dict) else None
            if not isinstance(keys, list) or reply.get('ok') is not True or not all(
                    isinstance(k, str) and re.fullmatch('[A-Za-z_][A-Za-z0-9_]*', k) for k in keys):
                raise self.HttpError(502, 'Could not check project keys.')
            hint = f"Missing keys on {self._label(machine)}: {', '.join(keys)}" if keys else ''
            return {'ok': True, 'machine': machine, 'folder': folder, 'hint': hint}
        if op == 'plan':
            return self.plan(body)
        if op == 'run':
            # Only a person in the app/web UI can approve and run installs. Never a tool or chat.
            self.app._by_person(origin)
            return self.run(body)
        raise self.HttpError(400, 'unknown prep action')

    def _requirements(self, body, machine, folder, source=None):
        names = body.get('need_accounts', [])
        if not isinstance(names, list) or len(names) > 16 or not all(
                isinstance(n, str) and n.strip() and n == n.strip() for n in names):
            raise self.HttpError(400, 'Check the required account names.')
        state = self._state(machine)
        if folder and 'prep_accounts' in (state.get('features') or []):
            owner = self._state(source) if source else state
            names = names + [a['id'] for a in owner.get('accounts') or []
                             if isinstance(a, dict) and isinstance(a.get('id'), str)
                             and folder in (a.get('folders') or [])]
        if names and 'prep_accounts' not in (self._state(machine).get('features') or []):
            raise self.HttpError(409, 'Update the destination before checking required accounts.')
        return sorted(set(names))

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

        req = {'verb': 'project_prep_plan', 'folder': inspect_folder, 'copy_plan': bool(copy_src)}
        names = self._requirements(body, machine, inspect_folder, inspect_machine)
        if 'prep_names' in (self._state(inspect_machine).get('features') or []):
            req.update(check_ties=True, inspect_source=bool(copy_src))
        if names and not copy_src:
            req['need_accounts'] = names
        res = self.app._call(inspect_machine, req, timeout=30)
        if not isinstance(res, dict) or not res.get('ok'):
            raise self.HttpError(502, (res or {}).get('error') or f'Could not inspect {inspect_folder} on {label}.')

        note = 'You see the commands here. They can run project and package scripts whose contents are not shown. These scripts can change files and tools outside this folder.'
        if copy_src:
            res = dict(res, missing_keys=[], missing_accounts=[], missing_tools=[])
            if 'prep_names' in (self._state(machine).get('features') or []) and isinstance(res.get('required_keys'), list):
                names = sorted(set(names + (res.get('required_accounts') or [])))
                check = self.app._call(machine, {'verb': 'project_prep_names', 'keys': res['required_keys'],
                                                 'need_accounts': names}, timeout=30)
                if not isinstance(check, dict) or check.get('ok') is not True or not all(
                        isinstance(check.get(k), list) for k in ('missing_keys', 'missing_accounts')):
                    raise self.HttpError(502, f'Could not check keys and accounts on {label}.')
                res.update(missing_keys=check['missing_keys'], missing_accounts=check['missing_accounts'])
                note += ' Tools are checked after copying.'
            else:
                note += ' Update both computers to check keys and accounts before copying.'
            probe = self.app._call(inspect_machine, {'verb': 'ws_probe', 'folder': inspect_folder}, timeout=30)
            try:
                copy_src['included_ignored'] = workspace.reviewed_files(probe)
            except ValueError as e:
                raise self.HttpError(409, str(e)) from e
        plan_hash = res.get('plan_hash') or ''
        ready = not copy_src and res.get('ready') is True
        ready_at = res.get('ready_at') if not copy_src else None
        if not names and not copy_src and plan_hash and 'ready' not in res:
            with self.lock:
                self.mem.open()
                kept = self.ready_map.get(self._ready_key(machine, inspect_folder))
                if isinstance(kept, dict) and kept.get('plan_hash') == plan_hash:
                    ready = True
                    ready_at = ready_at or kept.get('at')

        if any(res.get(k) for k in ('missing_keys', 'missing_tools', 'missing_accounts')):
            ready = False
        if not ready:
            ready_at = None
        state = self._state(machine)
        if state.get('agents_ok') is not False:
            for row in state.get('accounts') or []:
                if not isinstance(row, dict) or not row.get('id') or row.get('error') or row['id'] in names:
                    continue
                if row.get('signed_in') is False or row.get('method') == 'none' or (
                        row.get('auth') == 'api_key' and row.get('has_key') is False):
                    need = 'Check the key' if row.get('auth') == 'api_key' else 'Sign in'
                    note += f"\n{label}, {row.get('agent') or 'claude'}, {row['id']}: {need} if you use this account."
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
            'needs_approval': bool(copy_src) or (not ready and bool(steps) and res.get('needs_approval', True)),
            'needs_copy_from': copy_src,
            'scope': 'project',
            'note': note,
        }

    def _call_raw(self, machine, req, timeout=360):
        """Call the helper without stripping structured ok=False replies (such as need=replan or step results)."""
        fleet = getattr(self.app, 'fleet', None)
        if fleet is not None and callable(getattr(fleet, 'call', None)):
            try:
                return fleet.call(machine, req, timeout)
            except Exception as e:
                if hasattr(e, 'maybe_delivered'):
                    err = self.HttpError(502, str(e))
                    err.maybe_delivered = bool(e.maybe_delivered)
                    err.before_send = e.maybe_delivered is False
                    raise err from e
                raise
        return self.app._call(machine, req, timeout=timeout)

    def _kept_folder_error(self, label, run_folder, snap_id=None):
        err = self.HttpError(
            502,
            f'{label} stopped answering while preparation was running in {run_folder}. '
            f'The copied folder was kept so nothing is removed under a running command. '
            f'Check {label} before trying again.',
            {'kept_folder': run_folder, **({'snap_id': snap_id} if snap_id else {})},
        )
        err.maybe_delivered = True
        return err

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

        copy_from = body.get('copy_from')
        src_copy = None
        if copy_from is not None:
            if not isinstance(copy_from, dict):
                raise self.HttpError(400, 'copy_from must be an object with machine and folder')
            src_m = self.app._machine(copy_from.get('machine'))
            src_f = copy_from.get('folder')
            if src_m == machine:
                raise self.HttpError(400, 'Choose a different computer to copy from.')
            if not isinstance(src_f, str) or not src_f.strip():
                raise self.HttpError(400, 'copy_from.folder is required')
            for name in (src_m, machine):
                if not {'workspace_snap', 'prep_copy'}.issubset(self._state(name).get('features') or ()):
                    raise self.HttpError(409, f'Update Switchboard on {self._label(name)} before copying and preparing.')
            ws = getattr(getattr(self.app, 'feat', None), 'workspace', None)
            if ws is None:
                raise self.HttpError(409, 'Copying a project before preparing is not available on this server.')
            src_copy = (ws, src_m, src_f.strip())

        import posixpath
        path = folder
        if self._state(machine).get('os') == 'windows':
            path = path.replace(chr(92), '/').casefold()
        rkey = (machine, posixpath.normpath(path))
        with self.lock:
            if rkey in self._running:
                raise self.HttpError(409, 'Preparation is already running for this folder.')
            names = self._requirements(body, machine, src_copy[2] if src_copy else folder, src_copy[1] if src_copy else None)
            self._running.add(rkey)
        work = None
        run_folder = folder
        try:
            if src_copy is not None:
                ws, src_m, src_f = src_copy
                if 'prep_names' in (self._state(src_m).get('features') or []):
                    source = self.app._call(src_m, dict(verb='project_prep_plan', folder=src_f, copy_plan=True,
                                                       inspect_source=True, check_ties=True), timeout=30)
                    if (not isinstance(source, dict) or source.get('ok') is not True or source.get('plan_hash') != plan_hash
                            or [s['command'] for s in source.get('steps') or []] != approved_commands):
                        raise self.HttpError(409, 'The project setup changed. Review it again before copying.')
                    if 'prep_names' in (self._state(machine).get('features') or []):
                        names = sorted(set(names + (source.get('required_accounts') or [])))
                work = ws.transfer(None, src_m, machine, {'folder': src_f, 'review_ignored': True}, None,
                                   allow_ignored=copy_from.get('included_ignored'))
                run_folder = work['folder']
            req = {
                'verb': 'project_prep_run',
                'folder': run_folder,
                'copy_plan': bool(src_copy),
                'plan_hash': plan_hash,
                'approved_commands': approved_commands,
            }
            if 'prep_names' in (self._state(machine).get('features') or []):
                req['check_ties'] = True
            if names:
                req['need_accounts'] = names
            if isinstance(body.get('timeout_s'), (int, float)) and not isinstance(body.get('timeout_s'), bool):
                req['timeout_s'] = body['timeout_s']
            # An interrupted rerun can invalidate a previous installation.
            with self.lock:
                if self.mem.open() and self.ready_map.pop(self._ready_key(machine, run_folder), None) is not None:
                    try:
                        self._save_ready()
                    except OSError:
                        pass
            res = self._call_raw(machine, req, timeout=360)
        except Exception as e:
            if work is not None and src_copy is not None:
                refused_before_run = (
                    isinstance(e, self.HttpError)
                    and (e.code < 500 or getattr(e, 'before_send', False))
                    and not getattr(e, 'maybe_delivered', False)
                )
                if refused_before_run:
                    src_copy[0].rollback(machine, work.get('snap_id'))
                    raise
                raise self._kept_folder_error(label, run_folder, work.get('snap_id')) from e
            raise
        finally:
            with self.lock:
                self._running.discard(rkey)

        if not isinstance(res, dict) or type(res.get('ok')) is not bool:
            if work is not None and src_copy is not None:
                raise self._kept_folder_error(label, run_folder, work.get('snap_id'))
            raise self.HttpError(502, f'Unexpected reply from {label}.')
        if res.get('need') == 'replan':
            if work is not None and src_copy is not None:
                src_copy[0].rollback(machine, work.get('snap_id'))
            raise self.HttpError(409, res.get('error') or 'Setup files changed. Review the updated commands first.', {
                'need': 'replan', 'plan': res.get('plan'),
            })
        if not res.get('ok'):
            results = res.get('results') if isinstance(res.get('results'), list) else []
            if work is not None and src_copy is not None:
                # A failed installer may leave background writers even after a nonzero exit.
                msg = (
                    f"{res.get('error') or 'Could not confirm that preparation finished.'} "
                    f'The copied folder ({run_folder}) was kept so nothing is removed under a running command. '
                    f'Check {label} before trying again.'
                )
                extra = {
                    'results': results, 'plan_hash': plan_hash, 'kept_folder': run_folder,
                    **({'snap_id': work.get('snap_id')} if work.get('snap_id') else {}),
                }
                raise self.HttpError(400, msg, extra)
            raise self.HttpError(400, res.get('error') or 'Preparation failed.', {
                'results': results, 'plan_hash': plan_hash,
            })

        ready = res.get('ready') is True and not any(res.get(k) for k in ('missing_keys', 'missing_tools', 'missing_accounts'))
        ready_at = (res.get('ready_at') or self.app.clock()) if ready else None
        with self.lock:
            if ready and self.mem.open():
                before = self.ready_map.copy()
                self.ready_map[self._ready_key(machine, run_folder)] = {'plan_hash': plan_hash, 'at': ready_at}
                try:
                    self._save_ready()
                except OSError:
                    self.ready_map = before  # the commands still completed
        out = {
            'ok': True,
            'machine': machine,
            'label': label,
            'folder': run_folder,
            'ready': ready,
            'ready_at': ready_at,
            'plan_hash': plan_hash,
            'results': res.get('results') or [],
            'missing_keys': res.get('missing_keys') or [],
            'missing_tools': res.get('missing_tools') or [],
            'missing_accounts': res.get('missing_accounts') or [],
        }
        if work is not None and src_copy is not None:
            out['copied_from'] = {'machine': src_copy[1], 'label': self._label(src_copy[1]), 'folder': src_copy[2]}
            out['snap_id'] = work.get('snap_id')
            out['excluded_secrets'] = work.get('excluded_secrets') or []
        return out
