"""Workspace snapshot transfer and remote command runner (#179, #225).

Coordinates #224 safe snapshots between two computers over the existing helper RPC channel.
Never runs git on the server: all git operations stay inside agent/sb.py's on-demand _Git.
"""
import math
import os
import re
import threading
import time
from pathlib import Path

import durable

SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
RUN_ID_RE = re.compile(r'r-[0-9a-f]{12}')


def _repos_match(src_repo, dst_repo):
    src_roots = set((src_repo or {}).get('roots') or ())
    dst_roots = set((dst_repo or {}).get('roots') or ())
    if src_roots and dst_roots:
        return bool(src_roots & dst_roots)
    sk, dk = (src_repo or {}).get('remote_key'), (dst_repo or {}).get('remote_key')
    if sk and dk and sk != dk:
        return False
    return True


def reviewed_files(probe):
    files = probe.get('included_ignored') or []
    if isinstance(files, list) and len(files) > 100:
        raise ValueError('Reduce .worktreeinclude to at most 100 ignored files and preview again.')
    if isinstance(files, list):
        for path in files:
            if isinstance(path, str) and len(path) > 500:
                raise ValueError(f'Shorten this ignored path to 500 characters or remove it from .worktreeinclude: {path!r}')
    return _clean_allow_ignored(files)


def _clean_allow_ignored(val):
    if val is None:
        return []
    if not isinstance(val, list) or len(val) > 100 or not all(isinstance(x, str) and x.strip() and len(x) <= 500 for x in val):
        raise ValueError('allow_ignored must be a list of file paths')
    for path in val:
        if ('\\' in path or '\x00' in path or re.match(r'^[A-Za-z]:', path)
                or any(part.lower() in ('', '.', '..', '.git') for part in path.split('/'))):
            raise ValueError('Invalid ignored file path. Review the files again.')
    return list(val)


class Workspace:
    def __init__(self, app, state_dir, http_error):
        self.app = app
        self.state_dir = state_dir
        self.HttpError = http_error
        self._runs_lock = threading.Lock()
        self._runs = {}
        self._starting = set()
        self._tidy_after = 0
        self._dropping = set()
        self._runs_mem = durable.Memory(Path(state_dir) / 'remote_runs.json', self._take_runs, bak=False) if state_dir else None
        if self._runs_mem:
            self._runs_mem.open()

    def _take_runs(self, raw, _status):
        if not isinstance(raw, dict):
            return
        loaded = {
            rid: dict(rec) for rid, rec in raw.items()
            if isinstance(rid, str) and RUN_ID_RE.fullmatch(rid) and isinstance(rec, dict) and isinstance(rec.get('dst'), str)
        }

        for rid, rec in loaded.items():
            self._runs.setdefault(rid, rec)

    def _completed(self, run_id, reply):
        if reply.get('done') is True:
            with self._runs_lock:
                rec = self._runs.get(run_id)
                if rec and not rec.get('done'):
                    rec['done'] = True
                    self._save_runs()

    def _compact_finished(self):
        # Keep the retry barrier indefinitely, in at most 256 small indexes.
        now = time.time()
        if now < self._tidy_after:
            return
        self._tidy_after = now + 86400
        directory = Path(self.state_dir) / 'finished-runs'
        if directory.is_symlink() or not directory.is_dir():
            return
        buckets = {}
        for p in directory.iterdir():
            if (RUN_ID_RE.fullmatch(p.name) and not p.is_symlink() and p.is_file()
                    and p.stat().st_size == 0 and p.stat().st_mtime < now - 30 * 86400):
                buckets.setdefault(p.name[2:4], []).append(p)
        for prefix, paths in buckets.items():
            index = directory / (prefix + '.ids')
            if index.is_symlink():
                continue
            with index.open('ab') as stream:
                for p in paths:
                    stream.write((p.name + '\n').encode('ascii'))
                stream.flush()
                os.fsync(stream.fileno())
            if os.name != 'nt':
                fd = os.open(directory, os.O_RDONLY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
            for p in paths:
                p.unlink()

    def _finished(self, rid):
        directory = Path(self.state_dir) / 'finished-runs'
        try:
            (directory / rid).stat()
            return True
        except FileNotFoundError:
            pass
        try:
            with (directory / (rid[2:4] + '.ids')).open('rb') as stream:
                return any(rid.encode('ascii') in line for line in stream)
        except FileNotFoundError:
            return False

    def _save_runs(self, required=False):
        if not self._runs_mem:
            return
        if not self._runs_mem.open():
            if required:
                raise self.HttpError(503, 'Cannot save the command. Nothing started.')
            return
        keep = dict(sorted(self._runs.items(), key=lambda kv: kv[1].get('started_at') or 0)[-200:])
        for rid, rec in self._runs.items():
            if not rec.get('done') or rec.get('drop_pending') or (rec.get('snap_id') and not rec.get('dropped')):
                keep[rid] = rec
        try:
            for rid in self._runs.keys() - keep.keys():
                # Eviction must never make an old retry look like a fresh command.
                directory = Path(self.state_dir) / 'finished-runs'
                directory.mkdir(exist_ok=True, mode=0o700)
                (directory / rid).touch(mode=0o600)
            self._runs_mem.save(keep)
            self._runs = keep
            try:
                self._compact_finished()
            except OSError:
                pass  # the command record is durable even if housekeeping failed
            if os.name != 'nt':
                try:
                    os.chmod(self._runs_mem.path, 0o600)
                except OSError:
                    pass
        except OSError:
            if required:
                raise self.HttpError(503, 'Cannot save the command. Nothing started.')

    def _label(self, name):
        return self.app._label(name) if hasattr(self.app, '_label') else name

    def _target_os(self, machine):
        st = (self.app.fleet.state.get(machine) or {}) if hasattr(self.app, 'fleet') else {}
        plat = (st.get('platform') or st.get('os') or '').lower()
        if 'win' in plat:
            return 'windows'
        if 'darwin' in plat or 'mac' in plat:
            return 'macos'
        if 'linux' in plat:
            return 'linux'
        return None

    def _require_ready(self, machine, feat='workspace_snap', verb_hint='copying uncommitted files'):
        st = (self.app.fleet.state.get(machine) or {}) if hasattr(self.app, 'fleet') else {}
        label = self._label(machine)
        if st and (st.get('online') is False or st.get('ok') is False):
            raise self.HttpError(409, f'{label} is offline right now.')
        feats = st.get('features')
        if isinstance(feats, list) and feat not in feats:
            raise self.HttpError(409, f'Update Switchboard on {label} before {verb_hint}.')

    def _require_remote_run_allowed(self, machine):
        """Remote commands stay off on every computer until a person turns them on in Settings for that computer."""
        fleet = getattr(self.app, 'fleet', None)
        cfg = (getattr(fleet, 'machines', None) or {}).get(machine) if fleet else None
        if not isinstance(cfg, dict) or cfg.get('remote_run') is not True:
            label = self._label(machine)
            raise self.HttpError(403, f'Remote commands are turned off on {label}. Turn them on for {label} in Settings.')

    def _resolve_dst_folder(self, src, dst, sid, folder):
        """When the caller leaves `folder` blank (e.g. desktop Move), look up the matching project copy on `dst`."""
        if folder:
            return folder
        fleet = getattr(self.app, 'fleet', None)
        feat = getattr(self.app, 'feat', None)
        if not fleet or not feat or not getattr(feat, 'projects', None):
            return folder
        src_sessions = (fleet.state.get(src) or {}).get('sessions') or []
        src_folder = next((s.get('folder') for s in src_sessions if isinstance(s, dict) and s.get('sid') == sid), None)
        if not src_folder:
            return folder
        try:
            pid = feat.projects.project_of(src, src_folder)
            if pid:
                for copy in feat.projects.copies(pid):
                    if copy.get('machine') == dst and copy.get('folder'):
                        return copy['folder']
        except Exception:
            pass
        return folder

    def _call(self, jid, machine, req, timeout=60):
        if jid and hasattr(self.app, '_reach'):
            return self.app._reach(jid, machine, req)
        return self.app._call(machine, req, timeout=timeout)

    def preview_continue(self, body):
        """Preview carrying uncommitted work on POST /api/continue (preview: true) or /api/continue/preview."""
        src = self.app._machine(body.get('machine'))
        dst = self.app._machine(body.get('to'))
        sid = body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self.HttpError(400, 'bad session id')
        folder = body.get('folder') or ''
        if not isinstance(folder, str):
            raise self.HttpError(400, 'folder must be text')
        folder = self._resolve_dst_folder(src, dst, sid, folder)
        try:
            allow_ignored = _clean_allow_ignored(body.get('allow_ignored'))
        except ValueError as e:
            raise self.HttpError(400, str(e))
        for m in (src, dst):
            st = (self.app.fleet.state.get(m) or {}) if hasattr(self.app, 'fleet') else {}
            if st and (st.get('online') is False or st.get('ok') is False):
                return {'ok': True, 'supported': True, 'can_carry': False, 'reason': f'{self._label(m)} is offline right now.'}
            feats = st.get('features')
            if isinstance(feats, list) and 'workspace_snap' not in feats:
                return {'ok': True, 'supported': False, 'can_carry': False,
                        'reason': f'Update Switchboard on {self._label(m)} before carrying uncommitted files along.'}
        probe = self.app._call(src, {'verb': 'ws_probe', 'sid': sid, 'allow_ignored': allow_ignored,
                                     'target_os': self._target_os(dst)}, timeout=30)
        if not probe.get('can_snapshot'):
            return {'ok': True, 'supported': True, 'can_carry': False,
                    'reason': probe.get('reason') or 'Uncommitted work cannot be copied from this folder.',
                    'why': probe.get('why')}
        try:
            included = reviewed_files(probe)
        except ValueError as e:
            return {'ok': True, 'supported': True, 'can_carry': False, 'reason': str(e)}
        dst_repo = None
        if not body.get('create'):
            try:
                have = self.app._call(dst, {'verb': 'ws_have', 'folder': folder}, timeout=30)
                dst_repo = have.get('repo')
            except self.HttpError as e:
                return {'ok': True, 'supported': True, 'can_carry': False, 'reason': str(e)}
            if not _repos_match(probe.get('repo'), dst_repo):
                return {'ok': True, 'supported': True, 'can_carry': False,
                        'reason': f'The folder on {self._label(dst)} is a different git repository.'}
        return {
            'ok': True, 'supported': True, 'can_carry': True,
            'dst_folder': folder,
            'branch': probe.get('branch'), 'head': probe.get('head'),
            'detached': bool(probe.get('detached')), 'unborn': bool(probe.get('unborn')),
            'dirty': bool(probe.get('dirty')),
            'counts': {'staged': probe.get('staged', 0), 'unstaged': probe.get('unstaged', 0), 'untracked': probe.get('untracked', 0)},
            'excluded_secrets': probe.get('excluded_secrets') or [],
            'ignored_files': probe.get('ignored_files') or [],
            'included_ignored': included,
            'worktree_include': probe.get('worktree_include') or [],
        }

    def transfer(self, jid, src, dst, src_req, dst_folder, allow_ignored=None):
        """Copy a #224 snapshot from `src` into an isolated new worktree on `dst`. Never mutates `src` or `dst`'s main checkout."""
        self._require_ready(src, 'workspace_snap', 'copying uncommitted files')
        self._require_ready(dst, 'workspace_snap', 'receiving uncommitted files')
        try:
            allow_ignored = _clean_allow_ignored(allow_ignored)
        except ValueError as e:
            raise self.HttpError(400, str(e))
        standalone = dst_folder is None
        have_r = {} if standalone else self._call(jid, dst, {'verb': 'ws_have', 'folder': dst_folder}, timeout=30)
        snap_req = {'verb': 'ws_snapshot', **src_req, 'have': have_r.get('have') or [],
                    'allow_ignored': allow_ignored, 'target_os': self._target_os(dst)}
        if jid is not None:
            snap_req['review_ignored'] = True
        snap_r = self._call(jid, src, snap_req, timeout=60)
        included = snap_r.get('included_ignored', [])
        if snap_req.get('review_ignored') and (
                not isinstance(included, list) or (snap_r.get('ignored_b64') and not included)
                or any(path not in allow_ignored for path in included)):
            raise self.HttpError(409, 'The ignored files changed. Review the copy again before continuing.')
        apply_req = {
            'verb': 'ws_apply', 'folder': dst_folder, 'standalone': standalone, 'snap_id': snap_r['snap_id'],
            'bundle_b64': snap_r['bundle_b64'], 'ignored_b64': snap_r.get('ignored_b64') or '',
            'repo': snap_r.get('repo') or {}, 'branch': snap_r.get('branch'), 'head': snap_r.get('head'),
            'detached': bool(snap_r.get('detached')), 'unborn': bool(snap_r.get('unborn')),
            'manifest': snap_r.get('manifest') or {},
        }
        apply_r = self._call(jid, dst, apply_req, timeout=60)
        return {
            'snap_id': snap_r['snap_id'],
            'folder': apply_r['folder'],
            'path': apply_r.get('path'),
            'branch': snap_r.get('branch'),
            'head': snap_r.get('head'),
            'detached': bool(snap_r.get('detached')),
            'unborn': bool(snap_r.get('unborn')),
            'incremental': bool(snap_r.get('incremental')),
            'counts': snap_r.get('counts') or {},
            'verified': apply_r.get('verified', 0),
            'excluded_secrets': snap_r.get('excluded_secrets') or [],
            'included_ignored': snap_r.get('included_ignored') or [],
            'ignored_files': snap_r.get('ignored_files') or [],
        }

    def rollback(self, dst, snap_id):
        """Best-effort cleanup of an isolated snapshot worktree when a later step fails."""
        if not snap_id:
            return
        try:
            self.app._call(dst, {'verb': 'ws_drop', 'snap_id': snap_id}, timeout=20)
        except Exception:
            pass

    @staticmethod
    def work_note(work):
        """Short plain note on what moved and what stayed behind."""
        if not isinstance(work, dict):
            return ''
        parts = [f"Working copy moved into a new isolated worktree ({work.get('folder')})."]
        sec = work.get('excluded_secrets') or []
        if sec:
            parts.append('Kept on the first computer (looks like secrets): ' + ', '.join(sec) + '.')
        inc = work.get('included_ignored') or []
        if inc:
            parts.append('Included ignored files: ' + ', '.join(inc) + '.')
        ign = work.get('ignored_files') or []
        if ign:
            shown = ign[:10]
            more = f' (+{len(ign) - len(shown)} more)' if len(ign) > len(shown) else ''
            parts.append('Ignored files left behind: ' + ', '.join(shown) + more + '.')
        return ' '.join(parts)

    # ------------------------------------------------------------ Remote command runner (#225)
    def start_remote_run(self, body):
        """POST /api/remote_run: copy #224 snapshot (when requested) and run one command on destination."""
        dst = self.app._machine(body.get('to') or body.get('machine'))
        command = body.get('command')
        if isinstance(command, str):
            if not command.strip() or len(command) > 4000:
                raise self.HttpError(400, 'command must be non-empty text')
        elif isinstance(command, list) and command and all(isinstance(x, str) for x in command):
            pass
        else:
            raise self.HttpError(400, 'command must be non-empty text or argument list')
        folder = body.get('folder') or ''
        if not isinstance(folder, str):
            raise self.HttpError(400, 'folder must be text')

        run_id = body.get('run_id')
        if run_id is not None:
            if not isinstance(run_id, str) or not RUN_ID_RE.fullmatch(run_id):
                raise self.HttpError(400, 'bad run_id')
        else:
            run_id = 'r-' + os.urandom(6).hex()

        with self._runs_lock:
            if run_id in self._starting:
                raise self.HttpError(409, 'This command is starting. Check it again with the same run ID.')
            self._starting.add(run_id)
        try:
            return self._start_once(body, run_id, dst, command, folder)
        finally:
            with self._runs_lock:
                self._starting.discard(run_id)

    def _start_once(self, body, run_id, dst, command, folder):
        # Idempotent retry: never snapshot or run twice for the same run_id
        with self._runs_lock:
            if self._runs_mem and not self._runs_mem.open():
                raise self.HttpError(503, 'The command history could not be read. Try again shortly.')
            existing = self._runs.get(run_id)
            if not existing and self.state_dir and body.get('reattach') is not True:
                try:
                    finished = self._finished(run_id)
                except OSError:
                    raise self.HttpError(503, 'Cannot check past commands. Nothing started.')
                if finished:
                    raise self.HttpError(409, 'This command already finished. Nothing started.')
        if existing or body.get('reattach') is True:
            if existing and existing['dst'] != dst:
                raise self.HttpError(409, 'That command ID belongs to another computer.')
            self._require_ready(dst, 'remote_run', 'checking remote commands')
            poll = self.app._call(dst, {'verb': 'cmd_poll', 'run_id': run_id, 'offset': 0}, timeout=20)
            if not existing:
                existing = {'run_id': run_id, 'dst': dst, 'snap_id': poll.get('snap_id'), 'started_at': time.time()}
                with self._runs_lock:
                    self._runs[run_id] = existing
                    self._save_runs()
            self._completed(run_id, poll)
            return {
                'ok': True, 'run_id': run_id, 'again': True, 'machine': existing['dst'],
                'state': poll.get('state', 'running'), 'done': bool(poll.get('done')),
                'exit_code': poll.get('exit_code'), 'snap_id': existing.get('snap_id'),
                'folder': existing.get('folder'),
                'included_ignored': existing.get('included_ignored') or [],
                'excluded_secrets': existing.get('excluded_secrets') or [],
                'ignored_files': existing.get('ignored_files') or [],
            }

        self._require_ready(dst, 'remote_run', 'running remote commands')
        self._require_remote_run_allowed(dst)
        carry_work = body.get('carry_work') is True or (body.get('carry_work') is not False and bool(body.get('sid') or body.get('src_folder')))
        src = None
        if carry_work or body.get('machine') is not None:
            src = self.app._machine(body.get('machine'))
        fo = getattr(getattr(self.app, 'feat', None), 'failover', None)
        if fo is not None and fo.is_push_or_deploy_command(command):
            blocked = fo.push_blocked_reason(dst, sid=body.get('sid'), folder=folder)
            if not blocked and src:
                blocked = fo.push_blocked_reason(src, sid=body.get('sid'), folder=body.get('src_folder'))
            if blocked:
                raise self.HttpError(409, blocked, {'need': 'resolve_failover'})
        work = None
        run_folder = folder
        if carry_work:
            src_req = {}
            if isinstance(body.get('sid'), str) and SID_RE.fullmatch(body['sid']):
                src_req['sid'] = body['sid']
            elif isinstance(body.get('src_folder'), str) and body['src_folder']:
                src_req['folder'] = body['src_folder']
            else:
                raise self.HttpError(400, 'carry_work requires sid or src_folder on the source computer')
            work = self.transfer(None, src, dst, src_req, folder, allow_ignored=body.get('allow_ignored'))
            run_folder = work['folder']

        cmd_req = {
            'verb': 'cmd_run', 'run_id': run_id, 'folder': run_folder,
            'command': command, 'snap_id': work['snap_id'] if work else None,
        }
        if isinstance(body.get('timeout_s'), (int, float)) and not isinstance(body.get('timeout_s'), bool):
            t_val = float(body['timeout_s'])
            if not math.isfinite(t_val) or t_val <= 0:
                raise self.HttpError(400, 'timeout_s must be a positive number')
            cmd_req['timeout_s'] = body['timeout_s']
        rec = {
            'run_id': run_id, 'dst': dst, 'folder': run_folder,
            'snap_id': work['snap_id'] if work else None,
            'excluded_secrets': work['excluded_secrets'] if work else [],
            'ignored_files': work['ignored_files'] if work else [],
            'included_ignored': work['included_ignored'] if work else [],
            'started_at': time.time(),
        }
        try:
            with self._runs_lock:
                self._runs[run_id] = rec
                try:
                    self._save_runs(required=True)
                except Exception:
                    self._runs.pop(run_id, None)
                    raise
        except Exception:
            if work is not None:
                self.rollback(dst, work['snap_id'])
            raise
        try:
            self._require_remote_run_allowed(dst)
            r = self.app._call(dst, cmd_req, timeout=30)
        except Exception as e:
            # Keep both the command lookup and the working folder if the reply may have been lost.
            if isinstance(e, self.HttpError) and e.code < 500 and not getattr(e, 'maybe_delivered', False):
                with self._runs_lock:
                    self._runs.pop(run_id, None)
                    self._save_runs()
                if work is not None:
                    self.rollback(dst, work['snap_id'])
                msg = str(e)
                if any(x in msg.lower() for x in ('does not allow', 'rules', 'turned off')):
                    raise self.HttpError(403, msg)
            raise
        self._completed(run_id, r)
        return {
            'ok': True, 'run_id': run_id, 'again': bool(r.get('again')), 'machine': dst,
            'state': r.get('state', 'running'), 'done': bool(r.get('done')),
            'exit_code': r.get('exit_code'), 'snap_id': rec['snap_id'],
            'folder': run_folder, 'excluded_secrets': rec['excluded_secrets'],
            'included_ignored': rec['included_ignored'], 'ignored_files': rec['ignored_files'],
        }

    def _lookup_run(self, run_id):
        with self._runs_lock:
            if self._runs_mem and not self._runs_mem.open():
                raise self.HttpError(503, 'The command history could not be read. Try again shortly.')
            rec = self._runs.get(run_id)
        if not rec:
            raise self.HttpError(404, 'No such remote command run.')
        return rec

    def poll_remote_run(self, run_id, query=None):
        """GET /api/remote_run/<run_id>?offset=0&wait_s=0: stream incremental output."""
        if not RUN_ID_RE.fullmatch(run_id):
            raise self.HttpError(400, 'bad run_id')
        rec = self._lookup_run(run_id)
        self._require_ready(rec['dst'], 'remote_run', 'checking remote commands')
        query = query or {}
        try:
            offset = int((query.get('offset') or ['0'])[0])
            raw_wait = float((query.get('wait_s') or ['0'])[0])
        except ValueError:
            raise self.HttpError(400, 'bad offset or wait_s')
        if offset < 0 or not math.isfinite(raw_wait):
            raise self.HttpError(400, 'bad offset or wait_s')
        wait_s = min(max(raw_wait, 0.0), 300.0)
        deadline = time.monotonic() + wait_s
        while True:
            r = self.app._call(rec['dst'], {'verb': 'cmd_poll', 'run_id': run_id, 'offset': offset}, timeout=20)
            if r.get('done'):
                self._completed(run_id, r)
                dropped = self._finish_pending_drop(run_id, r)
                out = dict(r, machine=rec['dst'], excluded_secrets=rec.get('excluded_secrets') or [])
                if dropped or rec.get('dropped'):
                    out['dropped'] = True
                elif rec.get('drop_pending'):
                    out['drop_pending'] = True
                return out
            if r.get('output') or time.monotonic() >= deadline:
                return dict(r, machine=rec['dst'], excluded_secrets=rec.get('excluded_secrets') or [])
            time.sleep(min(0.25, max(0.05, deadline - time.monotonic())))

    def _finish_pending_drop(self, run_id, reply):
        # An older helper cannot tell us whether a child may still be writing.
        if reply.get('done') is not True or reply.get('keep_work') is not False:
            return False
        with self._runs_lock:
            rec = self._runs.get(run_id)
            if not rec or not rec.get('drop_pending') or not rec.get('snap_id') or run_id in self._dropping:
                return False
            if reply.get('run_id') != run_id or reply.get('snap_id') != rec['snap_id']:
                return False
            self._dropping.add(run_id)
            dst, snap_id = rec['dst'], rec['snap_id']
        try:
            self.app._call(dst, {'verb': 'ws_drop', 'snap_id': snap_id}, timeout=20)
        except Exception:
            with self._runs_lock:
                self._dropping.discard(run_id)
            return False
        with self._runs_lock:
            self._dropping.discard(run_id)
            cur = self._runs.get(run_id)
            if cur:
                cur['drop_pending'] = False
                cur['dropped'] = True
                self._save_runs()
        return True

    def fetch_remote_file(self, run_id, query=None, admit=None):
        """GET /api/remote_run/<run_id>/file?path=<rel>: bring one named non-secret artifact back."""
        if not RUN_ID_RE.fullmatch(run_id):
            raise self.HttpError(400, 'bad run_id')
        rec = self._lookup_run(run_id)
        self._require_ready(rec['dst'], 'remote_run', 'fetching files from remote commands')
        path = ((query or {}).get('path') or [''])[0]
        if not path:
            raise self.HttpError(400, 'path is required')
        meter = admit(rec['dst']) if admit else None
        req = {'verb': 'cmd_fetch_file', 'run_id': run_id, 'path': path}
        if meter:
            req['file_limit'] = meter.take()['left']
        try:
            result = self.app._call(rec['dst'], req, timeout=30)
            if meter:
                import relay_files
                if result.get('too_large'):
                    raise self.HttpError(429, relay_files.FULL)
                meter.pace(meter.take(result.get('size'), True)['slow'])
            return result
        except self.HttpError as e:
            if 'secret' in str(e).lower() or 'key' in str(e).lower() or 'outside' in str(e).lower():
                raise self.HttpError(403, str(e))
            raise

    def stop_remote_run(self, run_id, body=None):
        """POST /api/remote_run/<run_id>/stop: stop the command and optionally drop its snapshot worktree."""
        if not RUN_ID_RE.fullmatch(run_id):
            raise self.HttpError(400, 'bad run_id')
        rec = self._lookup_run(run_id)
        self._require_ready(rec['dst'], 'remote_run', 'stopping remote commands')
        want_drop = isinstance(body, dict) and body.get('drop') is True
        if want_drop and rec.get('snap_id') and not rec.get('dropped'):
            with self._runs_lock:
                cur = self._runs.get(run_id)
                if cur:
                    cur['drop_pending'] = True
                    self._save_runs()
        r = self.app._call(rec['dst'], {'verb': 'cmd_stop', 'run_id': run_id}, timeout=20)
        self._completed(run_id, r)
        dropped = self._finish_pending_drop(run_id, r)
        out = dict(r, machine=rec['dst'])
        if dropped or rec.get('dropped'):
            out['dropped'] = True
        elif rec.get('drop_pending'):
            out['drop_pending'] = True
        return out
