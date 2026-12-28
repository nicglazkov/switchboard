"""Shared instruction and rule files across computers (#222).

Manages the person's own instructions, skill Markdown and selected Claude and Codex preferences:
  - ~/.claude/CLAUDE.md
  - ~/.claude/rules/<rel>.md (and .txt)
  - ~/.claude/agents/<rel>.md
  - ~/.codex/AGENTS.md
  - ~/.gemini/GEMINI.md

Never touches hooks, sign-in files, tokens, permission settings, or any file
that looks like it holds a key or secret. Only a person's click in the app can
change sharing mode, apply writes, or undo. Every write saves a backup beside
the state folder (and on the target computer) so one click undoes it.
"""
import concurrent.futures, difflib, hashlib, json, os, re, tempfile, threading, time, uuid
from contextlib import contextmanager
from pathlib import Path

import durable

MODES = ('only_here', 'shared')
SYNC_FILE_MAX = 256 * 1024
BACKUP_KEEP = 20

# Strict allowlist for manageable file IDs.
FIXED_IDS = {
    'claude:CLAUDE.md': ('~/.claude/CLAUDE.md', 'claude', 'Instructions'),
    'codex:AGENTS.md': ('~/.codex/AGENTS.md', 'codex', 'Instructions'),
    'claude:preferences': ('~/.claude/settings.json (preferences)', 'claude', 'Preferences'),
    'codex:preferences': ('~/.codex/config.toml (preferences)', 'codex', 'Preferences'),
    'gemini:GEMINI.md': ('~/.gemini/GEMINI.md', 'gemini', 'Instructions'),
}
_SEG_RE = re.compile(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,119}$')
_FORBIDDEN_PART_RE = re.compile(
    r'(^|[._-])(hook|hooks|token|tokens|secret|secrets|auth|cred|creds|credentials|key|keys|password|passwd|permission|permissions|settings)([._-]|$)',
    re.I,
)
_FORBIDDEN_EXTS = {'.json', '.jsonl', '.key', '.pem', '.p12', '.pfx', '.env', '.sh', '.bash', '.zsh', '.ps1', '.bat', '.cmd', '.py', '.js', '.ts'}

# Content secret/key patterns: if a file looks like it holds a key, refuse with the reason.
_SECRET_RULES = (
    (re.compile(r'-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----'), 'Looks like it contains a private key block.'),
    (re.compile(r'\bsk-ant-[A-Za-z0-9_-]{16,}\b'), 'Looks like it contains an Anthropic API key.'),
    (re.compile(r'\bsk-(?:proj-|live-|test-)?[A-Za-z0-9_-]{20,}\b'), 'Looks like it contains an API key (sk-...).'),
    (re.compile(r'\bAIza[0-9A-Za-z_-]{30,}\b'), 'Looks like it contains a Google API key.'),
    (re.compile(r'\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{20,}\b'),
     'Looks like it contains a GitHub token.'),
    (re.compile(r'\bAKIA[0-9A-Z]{16}\b'), 'Looks like it contains an AWS access key.'),
    (re.compile(r'\bxox[baprs]-[0-9A-Za-z-]{16,}\b'), 'Looks like it contains a Slack token.'),
    (re.compile(r'\bhf_[A-Za-z0-9]{20,}\b'), 'Looks like it contains a Hugging Face token.'),
    (re.compile(r'\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b'),
     'Looks like it contains a JWT token.'),
    (re.compile(r'(?i)\bAuthorization\s*:\s*Bearer\s+[A-Za-z0-9._~+/=-]{20,}'),
     'Looks like it contains a Bearer authorization token.'),
    (re.compile(r'(?im)\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|secret[_-]?key|client[_-]?secret|private[_-]?key|bearer[_-]?token|password|passwd)\b\s*[:=]\s*[\'"]?([A-Za-z0-9_/+=-]{16,})[\'"]?'),
     'Looks like it contains a hardcoded API key, token, or password.'),
)
_PLACEHOLDER_RE = re.compile(r'(?i)^(your[_-]|example|placeholder|changeme|replace|dummy|fake|test[_-]|xxx+|000+|\*+|<|\$\{)')


def scan_secret(text):
    """Return a plain refusal reason if text looks like it holds a key or secret, else None."""
    if not isinstance(text, str) or not text:
        return None
    if re.search(r"""(?im)(?:^|[\s{"'])(?:[\w-]*[_-])?(?:api[_-]?key|token|password|passwd|secret|access[_-]?key|auth[_-]?token)["']?\s*[:=]\s*["']?(?!your[_-]|example|placeholder|changeme|xxx+|\$|<)[^\s"']+""", text):
        return 'Looks like it contains a hardcoded key, token or password.'
    for rx, reason in _SECRET_RULES:
        for m in rx.finditer(text):
            val = m.group(1) if m.lastindex else m.group(0)
            if _PLACEHOLDER_RE.match(val):
                continue
            if len(set(val)) <= 2:  # e.g. xxxxxxxxxxxxxxxx
                continue
            return reason
    return None


def check_file_id(file_id):
    """Validate and describe an allowlisted file_id -> (path_shown, agent, group). Raises ValueError if forbidden."""
    if not isinstance(file_id, str) or not file_id or '\x00' in file_id or '\\' in file_id:
        raise ValueError('Invalid file id.')
    if file_id in FIXED_IDS:
        return FIXED_IDS[file_id]
    skill = re.fullmatch(r'(claude|codex):skills/([a-z0-9][a-z0-9-]{0,63})/SKILL[.]md', file_id)
    if skill and not _FORBIDDEN_PART_RE.search(skill[2]):
        return f'~/.{skill[1]}/skills/{skill[2]}/SKILL.md', skill[1], 'Skills'
    for prefix, shown_root, group, exts, max_depth in (
        ('claude:rules/', '~/.claude/rules/', 'Rules', ('.md', '.txt'), 4),
        ('claude:agents/', '~/.claude/agents/', 'Saved agents', ('.md',), 3),
    ):
        if file_id.startswith(prefix):
            rel = file_id[len(prefix):]
            parts = rel.split('/')
            if not parts or len(parts) > max_depth:
                raise ValueError('That file path is not allowed for sharing.')
            for p in parts:
                if not _SEG_RE.fullmatch(p) or p in ('.', '..'):
                    raise ValueError('That file path is not allowed for sharing.')
                if _FORBIDDEN_PART_RE.search(p):
                    raise ValueError('Hooks, sign-in files, tokens, and permission settings are never synced.')
            low = parts[-1].lower()
            if any(low.endswith(ext) for ext in _FORBIDDEN_EXTS) or not any(low.endswith(ext) for ext in exts):
                raise ValueError('Only plain Markdown/text instruction files can be shared.')
            return f'{shown_root}{rel}', 'claude', group
    raise ValueError('Choose instructions, rules, saved agents or a skill instruction file.')


LOCAL_MARK = '<!-- switchboard:local -->'


def _local_tail(text, previous):
    # Only a new section after the exact last shared bytes is a local addition.
    prefix, mark, tail = text.partition(LOCAL_MARK)
    if not mark or not previous:
        return ''
    # Hash the common part once, even for a file ending in thousands of blank lines.
    start = len(prefix.rstrip('\r\n'))
    digest = hashlib.sha256(prefix[:start].encode('utf-8'))
    for cut in range(start, len(prefix) + 1):
        if digest.hexdigest() == previous:
            return prefix[cut:] + mark + tail
        if cut < len(prefix):
            digest.update(prefix[cut].encode('ascii'))
    return ''


def _sha256(text):
    return hashlib.sha256(text.encode('utf-8')).hexdigest()


def _unified_diff(old_text, new_text, path_shown, source_label, target_label):
    old_lines = (old_text or '').splitlines(keepends=True)
    new_lines = (new_text or '').splitlines(keepends=True)
    lines = list(difflib.unified_diff(
        old_lines,
        new_lines,
        fromfile=f'{target_label}:{path_shown}',
        tofile=f'{source_label}:{path_shown}',
        n=3,
    ))
    return ''.join(lines)


def _atomic_write_text(path, text):
    """Write UTF-8 text via a temporary file in the same directory, fsync, and os.replace."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix='.sb-tmp-', dir=str(path.parent))
    try:
        with os.fdopen(fd, 'wb') as f:
            f.write(text.encode('utf-8'))
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


class SharedFiles:
    def __init__(self, app, http_error):
        self.app, self.HttpError = app, http_error
        self.file = Path(app.state_dir) / 'shared_files.json'
        self.backup_dir = Path(app.state_dir) / 'shared-backups'
        self.lock = threading.RLock()
        self.state = {'modes': {}, 'sources': {}, 'synced': {}, 'history': {}}
        self.mem = durable.Memory(self.file, self._take)
        self.mem.open()

    def _take(self, d, status):
        d = d if isinstance(d, dict) else {}
        self.state = {
            'notes': {
                k: v for k, v in (d.get('notes') or {}).items()
                if isinstance(k, str) and isinstance(v, dict)
                and v.get('scope') in ('user', 'project', 'computer') and isinstance(v.get('machine'), str)
                and isinstance(v.get('group'), str)
                and isinstance(v.get('name'), str) and isinstance(v.get('label'), str)
            },
            'revision': str(d.get('revision') or '0'),
            'removed': [x for x in (d.get('removed') or []) if isinstance(x, str)],
            'modes': {k: v for k, v in (d.get('modes') or {}).items() if isinstance(k, str) and v in MODES},
            'sources': {k: v for k, v in (d.get('sources') or {}).items() if isinstance(k, str) and isinstance(v, str)},
            'synced': {
                k: {m: s for m, s in v.items() if isinstance(m, str) and isinstance(s, str)}
                for k, v in (d.get('synced') or {}).items() if isinstance(k, str) and isinstance(v, dict)
            },
            'history': {k: list(v)[-BACKUP_KEEP:] for k, v in (d.get('history') or {}).items() if isinstance(k, str) and isinstance(v, list)},
        }

    def _save_server_backup(self, batch_id, machine, file_id, existed, text):
        """Keep a backup copy beside the state folder via atomic temp-file writes."""
        try:
            self.backup_dir.mkdir(parents=True, exist_ok=True)
            safe = re.sub(r'[^A-Za-z0-9._-]+', '_', f'{batch_id}_{machine}_{file_id}')[:180]
            meta = {'batch_id': batch_id, 'machine': machine, 'id': file_id, 'existed': existed,
                    'at': self.app.clock(), 'sha256': _sha256(text) if existed and isinstance(text, str) else None}
            _atomic_write_text(self.backup_dir / f'{safe}.json', json.dumps(meta, indent=2))
            if existed and isinstance(text, str):
                _atomic_write_text(self.backup_dir / f'{safe}.bak', text)
        except OSError:
            return False
        return True

    def _retire_backup(self, batch, machine, fid):
        """Only expire a tracked pair whose metadata and contents still match."""
        if not isinstance(batch, str) or not re.fullmatch(r'sb-[0-9a-f]{12}', batch) or self.backup_dir.is_symlink():
            return
        safe = re.sub(r'[^A-Za-z0-9._-]+', '_', f'{batch}_{machine}_{fid}')[:180]
        info = self.backup_dir / f'{safe}.json'
        data = self.backup_dir / f'{safe}.bak'
        try:
            if info.is_symlink() or data.is_symlink() or not info.is_file():
                return
            meta = json.loads(info.read_text(encoding='utf-8'))
            if not isinstance(meta, dict) or (meta.get('batch_id'), meta.get('machine'), meta.get('id')) != (batch, machine, fid):
                return
            if meta.get('existed') is True:
                if not data.is_file() or hashlib.sha256(data.read_bytes()).hexdigest() != meta.get('sha256'):
                    return
                data.unlink()
            elif data.exists() or meta.get('existed') is not False:
                return
            info.unlink()
        except (ValueError, OSError):
            return

    def _fetch_all(self, names=None, meta_only=False, file_id=None):
        """Query online computers for their allowlisted files in parallel. Returns (machines_info, per_machine_files)."""
        fleet = self.app.fleet
        snap = fleet.snapshot()['machines']
        gone = set(getattr(fleet, 'unlinked', ()))
        wanted = set(names) if names is not None else None
        machines_info, online = [], []
        for m in snap:
            n = m['name']
            if wanted is not None and n not in wanted:
                continue
            if n in gone and str((fleet.machines.get(n) or {}).get('target') or '').startswith('node:'):
                continue
            label = m.get('label') or n
            is_on = bool(m.get('online'))
            feats = m.get('features') or []
            supported = (not feats) or ('shared_files' in feats)
            if file_id and file_id.endswith(':preferences') and 'share_prefs' not in feats:
                supported = False
            info = {'name': n, 'label': label, 'online': is_on, 'supported': supported, 'error': None}
            machines_info.append(info)
            if is_on and supported:
                online.append(info)

        per_machine = {}
        req = {'verb': 'sync_files_list'}
        if meta_only:
            req['meta_only'] = True
        if file_id:
            req['id'] = file_id

        def ask(info):
            try:
                r = self.app._call(info['name'], dict(req), timeout=15)
                rows = r.get('files')
                if not isinstance(rows, list):
                    raise ValueError('Could not check the shared files on this computer.')
                by_id = {}
                for row in rows:
                    if not isinstance(row, dict) or not isinstance(row.get('id'), str):
                        continue
                    try:
                        path_shown, agent, group = check_file_id(row['id'])
                    except ValueError:
                        continue
                    if row['id'] in by_id or (row.get('exists') is False and (row.get('sha256') or row.get('text') is not None)):
                        raise ValueError('The computer returned conflicting file details. Check this file again.')
                    text = row.get('text') if isinstance(row.get('text'), str) else None
                    refused = row.get('refused') if isinstance(row.get('refused'), str) and row.get('refused') else None
                    if refused:
                        text = None
                    if text is not None and not refused:
                        refused = scan_secret(text)
                    if refused:
                        text = None
                    if type(row.get('exists')) is not bool or (not meta_only and row['exists'] and not refused
                            and (text is None or row.get('sha256') and row['sha256'] != _sha256(text))):
                        raise ValueError('Could not confirm the file contents. Check this computer again.')
                    by_id[row['id']] = {
                        'id': row['id'],
                        'path_shown': path_shown,
                        'agent': agent,
                        'group': group,
                        'exists': bool(row.get('exists')),
                        'sha256': None if refused else (row.get('sha256') or (_sha256(text) if text is not None else None)),
                        'size': row.get('size') if isinstance(row.get('size'), int) else (len(text.encode('utf-8')) if text else 0),
                        'mtime': row.get('mtime'),
                        'text': text,
                        'refused': refused,
                    }
                if file_id and file_id not in by_id:
                    raise ValueError('Could not check this file. Try again in a moment.')
                return info['name'], by_id, None
            except Exception as e:
                msg = str(e)
                if 'unknown verb' in msg.lower():
                    info['supported'] = False
                    return info['name'], {}, 'Update Switchboard on this computer to share files with it.'
                return info['name'], {}, msg[:200]

        if online:
            with concurrent.futures.ThreadPoolExecutor(max_workers=min(8, len(online))) as ex:
                for n, by_id, err in ex.map(ask, online):
                    per_machine[n] = by_id
                    if err:
                        for info in machines_info:
                            if info['name'] == n:
                                info['error'] = err
        return machines_info, per_machine

    def _need_history(self):
        self.mem.need()
        if self.mem.dirty:
            self._save_history()

    def _save_history(self):
        try:
            self.mem.save(self.state)
        except OSError as e:
            raise self.HttpError(503, "Files changed, but the server couldn't save the undo history. Check storage and reopen shared files before restarting.") from e

    @contextmanager
    def _record_changes(self, changed):
        # A confirmed remote write cannot be rolled back by restoring a JSON snapshot.
        with self.lock:
            if changed:
                yield
                self._save_history()
            else:
                with self.mem.change(lambda: self.state):
                    yield

    def list_all(self):
        machines_info, per_machine = self._fetch_all(meta_only=True)
        found_ids = set()
        for by_id in per_machine.values():
            found_ids.update(by_id.keys())
        with self.lock:
            self._need_history()
            modes = dict(self.state['modes'])
            sources = dict(self.state['sources'])
            history = {k: list(v) for k, v in self.state['history'].items()}
        # Always include any fixed file that exists anywhere, plus any configured file, plus discovered rules/agents.
        all_ids = sorted(found_ids | set(modes.keys()) | set(FIXED_IDS.keys()),
                         key=lambda x: (0 if x == 'claude:CLAUDE.md' else 1 if x == 'codex:AGENTS.md'
                                        else 2 if x == 'gemini:GEMINI.md' else 3 if x.startswith('claude:rules/') else 4, x))
        out_files = []
        for fid in all_ids:
            try:
                path_shown, agent, group = check_file_id(fid)
            except ValueError:
                continue
            copies, refused_list, hashes, existing_count, checked_online = [], [], set(), 0, 0
            incomplete = False
            for m in machines_info:
                n, label = m['name'], m['label']
                rows = per_machine.get(n) or {}
                row = rows.get(fid)
                error = m['error']
                if not m['online'] or not m['supported']:
                    error = error or ('Offline' if not m['online'] else 'Update needed')
                    incomplete = True
                elif error:
                    incomplete = True
                else:
                    # Helpers stop discovery at 200 entries. Fixed files always have an explicit answer.
                    omitted = row is None and (fid in FIXED_IDS or len(rows) >= 200)
                    if omitted and fid.endswith(':preferences'):
                        error = 'Update the helper to check preferences.'
                        incomplete = True
                    elif omitted or (row and row['exists'] and not row['refused']
                                   and not re.fullmatch('[0-9a-f]{64}', str(row['sha256']))):
                        incomplete = True
                        error = 'Could not check this file on this computer.'
                if error:
                    copies.append({'machine': n, 'label': label, 'online': m['online'], 'supported': m['supported'],
                                   'exists': None, 'sha256': None, 'size': 0, 'mtime': None, 'refused': None,
                                   'error': error})
                    continue
                checked_online += 1
                if row and row.get('exists'):
                    existing_count += 1
                    if row.get('refused'):
                        refused_list.append({'machine': n, 'label': label, 'reason': row['refused']})
                    elif row.get('sha256'):
                        hashes.add(row['sha256'])
                    copies.append({'machine': n, 'label': label, 'online': True, 'supported': True, 'exists': True,
                                   'sha256': row.get('sha256'), 'size': row.get('size') or 0, 'mtime': row.get('mtime'),
                                   'refused': row.get('refused'), 'error': None})
                else:
                    copies.append({'machine': n, 'label': label, 'online': True, 'supported': True, 'exists': False,
                                   'sha256': None, 'size': 0, 'mtime': None, 'refused': None, 'error': None})
            # Skip fixed files that don't exist on any checked computer and aren't configured, unless none exist at all
            # (keep the three fixed top-level files listed so the user sees where they live even if empty on one computer).
            if fid not in FIXED_IDS and existing_count == 0 and fid not in modes:
                continue
            if refused_list:
                status = 'refused'
            elif incomplete or checked_online == 0:
                status = 'unknown'
            elif existing_count == 0:
                status = 'empty'
            elif existing_count == checked_online and len(hashes) == 1:
                status = 'same'
            elif existing_count == 1 and checked_online > 1:
                status = 'only_on_one'
            elif len(hashes) > 1 or existing_count < checked_online:
                status = 'different'
            else:
                status = 'same'
            hist = history.get(fid) or []
            last = hist[-1] if hist else None
            src = sources.get(fid)
            if not src and modes.get(fid) != 'shared':
                src = next((c['machine'] for c in copies if c['exists'] and not c['refused']), None)
            out_files.append({
                'id': fid,
                'path_shown': path_shown,
                'agent': agent,
                'group': group,
                'mode': modes.get(fid, 'only_here'),
                'source': src,
                'status': status,
                'refused': refused_list,
                'copies': copies,
                'can_undo': bool(last and last.get('backups')),
                'last_apply': {'batch_id': last['batch_id'], 'at': last['at'], 'source': last['source'],
                               'targets': sorted((last.get('backups') or {}).keys())} if last else None,
            })
        attention = {}
        library = getattr(getattr(self.app, 'feat', None), 'library', None)
        try:
            catalog = library.view() if library else {}
        except (OSError, ValueError, self.HttpError):
            catalog = None
        for m in machines_info:
            state = self.app.fleet.state.get(m['name']) or {}
            if not m['online'] or state.get('agents_ok') is False:
                continue
            lines = []
            for account in state.get('accounts') or []:
                if not isinstance(account, dict):
                    continue
                if account.get('error'):
                    continue
                need = self.app._account_need(account)
                if need:
                    action = {'key': 'Add a key', 'replace_key': 'Check the key',
                              'install': 'Install the agent', 'sign_in': 'Sign in'}[need]
                    lines.append('{}, {}, {}: {}'.format(m['label'], account.get('agent') or 'claude',
                                                          account.get('id') or 'default', action))
            if catalog is None:
                lines.append('Could not check Library tools.')
            for tool, status in (catalog or {}).get('machines', {}).get(m['name'], {}).items():
                if not status.get('connected') and tool in catalog.get('defaults', []):
                    lines.append(f"{m['label']}, {tool}: Review this tool in Library to add it here.")
                elif status.get('connected') and status.get('missing_secrets') and not status.get('error'):
                    lines.append(f"{m['label']}, {tool}: Add keys in Library: " + ', '.join(status['missing_secrets']))
            if lines:
                attention[m['name']] = lines
        return {'ok': True, 'machines': machines_info, 'files': out_files, 'attention': attention}

    def set_mode(self, body, origin):
        self.app._by_person(origin)
        fid = body.get('id')
        try:
            check_file_id(fid)
        except ValueError as e:
            raise self.HttpError(400, str(e))
        mode = body.get('mode')
        if mode not in MODES:
            raise self.HttpError(400, 'mode must be "only_here" or "shared"')
        src = body.get('source')
        if src is not None and (not isinstance(src, str) or src not in self.app.fleet.machines):
            raise self.HttpError(400, 'unknown source computer')
        with self.lock, self.mem.change(lambda: self.state):
            self.state['modes'][fid] = mode
            if src:
                self.state['sources'][fid] = src
        return {'ok': True, 'id': fid, 'mode': mode, 'source': self.state['sources'].get(fid)}

    def _resolve_plan(self, body):
        fid = body.get('id')
        try:
            path_shown, agent, group = check_file_id(fid)
        except ValueError as e:
            raise self.HttpError(400, str(e))
        source = body.get('source')
        if not isinstance(source, str) or source not in self.app.fleet.machines:
            raise self.HttpError(400, 'Choose a source computer.')
        targets = body.get('targets')
        if targets is not None:
            if not isinstance(targets, list) or not all(isinstance(t, str) and t in self.app.fleet.machines for t in targets):
                raise self.HttpError(400, 'targets must be a list of known computers')
            targets = list(dict.fromkeys(t for t in targets if t != source))
        else:
            targets = [m for m in self.app.fleet.machines if m != source]
        machines_info, per_machine = self._fetch_all([source, *targets], file_id=fid)
        by_info = {m['name']: m for m in machines_info}
        s_info = by_info.get(source)
        if not s_info or not s_info['online']:
            raise self.HttpError(409, f'{self.app._label(source)} is offline.')
        if not s_info['supported']:
            raise self.HttpError(409, f'Update Switchboard on {self.app._label(source)} to share files from it.')
        if s_info['error']:
            raise self.HttpError(502, s_info['error'])
        src_row = (per_machine.get(source) or {}).get(fid)
        if not src_row or not src_row.get('exists'):
            raise self.HttpError(400, f'{path_shown} does not exist on {self.app._label(source)}.')
        if src_row.get('refused'):
            raise self.HttpError(400, f'Refused to share {path_shown}: {src_row["refused"]}')
        src_text = src_row.get('text')
        if not isinstance(src_text, str):
            raise self.HttpError(400, f'Could not read {path_shown} on {self.app._label(source)}.')
        if LOCAL_MARK in src_text:
            raise self.HttpError(409, 'This file has local instructions. Choose a source without a local section.')
        secret_why = scan_secret(src_text)
        if secret_why:
            raise self.HttpError(400, f'Refused to share {path_shown}: {secret_why}')
        return fid, path_shown, source, targets, by_info, per_machine, src_row, src_text

    def missing_keys(self, machine, agent):
        state = self.app.fleet.state.get(machine) or {}
        if not state.get('online') or state.get('agents_ok') is False:
            return []
        return sorted({a['id'] for a in state.get('accounts') or [] if isinstance(a, dict)
                       and (a.get('agent') or 'claude') == agent and a.get('auth') == 'api_key'
                       and a.get('has_key') is False and isinstance(a.get('id'), str)})

    def diff(self, body):
        fid, path_shown, source, targets, by_info, per_machine, src_row, src_text = self._resolve_plan(body)
        src_sha = src_row.get('sha256') or _sha256(src_text)
        src_label = self.app._label(source)
        with self.lock:
            self._need_history()
            synced_map = dict(self.state['synced'].get(fid) or {})
        diffs, skipped_offline = [], []
        for t in targets:
            t_info = by_info.get(t) or {'name': t, 'label': self.app._label(t), 'online': False, 'supported': False, 'error': 'Offline'}
            if not t_info['online']:
                skipped_offline.append({'machine': t, 'label': t_info['label'], 'reason': 'Offline'})
                continue
            if not t_info['supported'] or t_info['error']:
                skipped_offline.append({'machine': t, 'label': t_info['label'], 'reason': t_info['error'] or 'Update needed'})
                continue
            row = (per_machine.get(t) or {}).get(fid)
            if row and row.get('refused'):
                diffs.append({'machine': t, 'label': t_info['label'], 'changed': False, 'target_exists': True,
                              'target_sha256': None, 'changed_since_share': False, 'refused': row['refused'], 'diff': ''})
                continue
            t_exists = bool(row and row.get('exists'))
            t_text = (row.get('text') or '') if t_exists else ''
            t_sha = (row.get('sha256') or _sha256(t_text)) if t_exists else None
            last_sha = synced_map.get(t)
            local = _local_tail(t_text, last_sha)
            proposed = src_text + local
            changed = (not t_exists) or (t_sha != _sha256(proposed))
            # No common revision means an existing different file is local too.
            changed_since_share = changed and not local and (t_exists if last_sha is None else t_sha != last_sha)
            if changed and changed_since_share:
                udiff = ('Local copy on ' + t_info['label'] + '\n' + (t_text if t_exists else '(removed)')
                         + '\nShared copy from ' + src_label + '\n' + src_text)
            else:
                udiff = _unified_diff(t_text if t_exists else '', proposed, path_shown, src_label, t_info['label']) if changed else ''
            if changed:
                missing = self.missing_keys(t, fid.split(':', 1)[0])
                if missing:
                    udiff = 'Missing API keys on ' + t_info['label'] + ': ' + ', '.join(missing) + '\n' + udiff
            diffs.append({'machine': t, 'label': t_info['label'], 'changed': changed, 'target_exists': t_exists,
                          'target_sha256': t_sha, 'changed_since_share': changed_since_share, 'refused': None, 'diff': udiff})
        return {
            'ok': True,
            'id': fid,
            'path_shown': path_shown,
            'source': source,
            'source_label': src_label,
            'source_sha256': src_sha,
            'diffs': diffs,
            'skipped_offline': skipped_offline,
        }

    def apply(self, body, origin):
        self.app._by_person(origin)
        with self.lock:
            self._need_history()
        fid, path_shown, source, targets, by_info, per_machine, src_row, src_text = self._resolve_plan(body)
        src_sha = src_row.get('sha256') or _sha256(src_text)
        if body.get('source_sha256') != src_sha or _sha256(src_text) != src_sha:
            raise self.HttpError(409, 'The source no longer matches the preview. Preview the changes again.')
        expected = body.get('expected') if isinstance(body.get('expected'), dict) else {}
        with self.lock:
            self._need_history()
            synced_map = dict(self.state['synced'].get(fid) or {})
        batch_id = f'sb-{uuid.uuid4().hex[:12]}'
        written, unchanged, refused, offline, backups = [], [], [], [], {}
        written_hashes = {}
        for t in targets:
            t_info = by_info.get(t)
            if not t_info or not t_info['online'] or not t_info['supported'] or t_info['error']:
                offline.append({'machine': t, 'label': self.app._label(t),
                                'reason': (t_info or {}).get('error') or 'Offline'})
                continue
            row = (per_machine.get(t) or {}).get(fid)
            if row and row.get('refused'):
                refused.append({'machine': t, 'label': t_info['label'], 'reason': row['refused']})
                continue
            t_exists = bool(row and row.get('exists'))
            t_sha = row.get('sha256') if t_exists else None
            local = _local_tail((row or {}).get('text') or '', synced_map.get(t))
            proposed = src_text + local
            if t_exists and t_sha == _sha256(proposed):
                unchanged.append(t)
                continue
            # Never overwrite a target file that changed on that computer since the last share.
            last_sha = synced_map.get(t)
            if last_sha is None and t_exists:
                refused.append({'machine': t, 'label': t_info['label'],
                                'reason': 'This computer has its own copy. Compare both texts before sharing.'})
                continue
            if last_sha is not None and t_sha != last_sha and not local:
                refused.append({
                    'machine': t,
                    'label': t_info['label'],
                    'reason': f'{path_shown} changed on {t_info["label"]} since the last share, so it was not overwritten.',
                })
                continue
            # Always pass expected_sha256 so a concurrent edit on the helper is never overwritten either.
            if t not in expected or expected[t] != t_sha:
                refused.append({'machine': t, 'label': t_info['label'],
                                'reason': 'The file no longer matches the preview. Preview the changes again.'})
                continue
            # Older helpers treat null as permission to overwrite anything.
            exp_sha = t_sha or ''
            req = {'verb': 'sync_file_write', 'id': fid, 'text': proposed, 'expected_sha256': exp_sha}
            if not self._save_server_backup(batch_id, t, fid, t_exists, row.get('text') if t_exists else None):
                refused.append({'machine': t, 'label': t_info['label'], 'reason': "Couldn't save a backup. Check server storage."})
                continue
            try:
                r = self.app._call(t, req, timeout=20)
                if r.get('id') != fid or not isinstance(r.get('backup_id'), str) or not r['backup_id']:
                    raise self.HttpError(502, 'Could not confirm the write or its backup. Check the copy.')
                backups[t] = r['backup_id']
                written_hashes[t] = _sha256(proposed)
                written.append(t)
            except Exception as e:
                if isinstance(e, self.HttpError) and e.code < 500 and not getattr(e, 'maybe_delivered', False):
                    self._retire_backup(batch_id, t, fid)
                    reason = str(e)[:200]
                else:
                    reason = 'Could not confirm the write or its backup. Check the copy.'
                refused.append({'machine': t, 'label': t_info['label'], 'reason': reason})
        with self._record_changes(written):
            if written or unchanged:
                self.state['modes'][fid] = 'shared'
                self.state['sources'][fid] = source
                smap = self.state['synced'].setdefault(fid, {})
                smap[source] = src_sha
                for m in written + unchanged:
                    smap[m] = src_sha
            retired = []
            if backups:
                hist = self.state['history'].setdefault(fid, [])
                hist.append({'batch_id': batch_id, 'at': self.app.clock(), 'source': source, 'backups': backups,
                             'previous': {m: synced_map[m] for m in written if m in synced_map},
                             'written_sha256': src_sha, 'written_hashes': written_hashes})
                retired = hist[:-BACKUP_KEEP]
                del hist[:-BACKUP_KEEP]
        for batch in retired:
            if isinstance(batch, dict) and isinstance(batch.get('backups'), dict):
                for computer in batch['backups']:
                    self._retire_backup(batch.get('batch_id'), computer, fid)
        return {
            'ok': True,
            'id': fid,
            'path_shown': path_shown,
            'batch_id': batch_id,
            'written': written,
            'unchanged': unchanged,
            'refused': refused,
            'offline': offline,
        }

    def undo(self, body, origin):
        self.app._by_person(origin)
        fid = body.get('id')
        try:
            path_shown, _, _ = check_file_id(fid)
        except ValueError as e:
            raise self.HttpError(400, str(e))
        want_batch = body.get('batch_id')
        with self.lock:
            self._need_history()
            hist = list(self.state['history'].get(fid) or [])
        if not hist:
            raise self.HttpError(404, f'There is no backup to undo for {path_shown}.')
        idx = next((i for i in range(len(hist) - 1, -1, -1) if not want_batch or hist[i].get('batch_id') == want_batch), None)
        if idx is None:
            raise self.HttpError(404, 'That backup batch was not found.')
        entry = hist[idx]
        backups = dict(entry.get('backups') or {})
        restored, offline, errors = [], [], []
        remaining = {}
        snap = {m['name']: m for m in self.app.fleet.snapshot()['machines']}
        _, copies = self._fetch_all(list(backups), meta_only=True, file_id=fid)
        for m, bid in backups.items():
            if not (snap.get(m) or {}).get('online'):
                offline.append({'machine': m, 'label': self.app._label(m), 'reason': 'Offline'})
                remaining[m] = bid
                continue
            current = (copies.get(m) or {}).get(fid) or {}
            if not current.get('sha256') or current['sha256'] != (entry.get('written_hashes') or {}).get(m, entry.get('written_sha256')):
                errors.append({'machine': m, 'label': self.app._label(m),
                               'reason': 'Could not confirm that the file still matches the shared copy.'})
                remaining[m] = bid
                continue
            try:
                reply = self.app._call(m, {'verb': 'sync_file_undo', 'id': fid, 'backup_id': bid}, timeout=20)
                if reply.get('id') != fid or reply.get('restored') is not True:
                    raise self.HttpError(502, 'Could not confirm the restore. Check the copy.')
                restored.append(m)
            except Exception as e:
                errors.append({'machine': m, 'label': self.app._label(m), 'reason': str(e)[:200]})
                remaining[m] = bid
        with self._record_changes(restored):
            cur = self.state['history'].get(fid) or []
            for i in range(len(cur) - 1, -1, -1):
                if cur[i].get('batch_id') == entry.get('batch_id'):
                    if remaining:
                        cur[i]['backups'] = remaining
                    else:
                        cur.pop(i)
                    break
            smap = self.state['synced'].get(fid)
            if isinstance(smap, dict):
                for m in restored:
                    previous = entry.get('previous')
                    if isinstance(previous, dict) and isinstance(previous.get(m), str):
                        smap[m] = previous[m]
                    else:
                        smap.pop(m, None)
        for machine in restored:
            self._retire_backup(entry.get('batch_id'), machine, fid)
        return {'ok': True, 'id': fid, 'path_shown': path_shown, 'restored': restored, 'offline': offline, 'errors': errors}

    @staticmethod
    def _project_version(group, note):
        # Only the reviewed contents are forgotten across copies, never a later edit.
        return _sha256(json.dumps([group, note['name'], note.get('text')]))

    @staticmethod
    def _legacy_version(group, note):
        return _sha256(json.dumps([group, note.get('agent'), note['name'], note.get('text')]))

    @staticmethod
    def _source_version(note):
        return _sha256(json.dumps(['source', note['machine'], note.get('agent'), note['name'], note.get('text')]))

    def project_notes(self, query, *, annotate=True, pairs=None):
        """GET /api/project_notes (#223): read-only notes kept by other computers' agents for the same project."""
        one = lambda k: (query.get(k) or [None])[0]
        machine = (one('machine') or '').strip()
        sid = (one('sid') or '').strip()
        project = (one('project') or '').strip()
        folder = (one('folder') or '').strip()
        exclude = (one('exclude') or machine or '').strip()
        if machine and sid:
            try:
                computer, s = self.app._session(machine, sid, look=False)
            except Exception:
                computer, s = None, None
            # A quiet chat ("stale" only means that), a slow computer or one agent's list that failed says nothing
            # against this chat's own folder.
            if not isinstance(s, dict) or not isinstance(computer, dict) or not computer.get('online'):
                raise self.HttpError(409, 'Could not check the project for this chat.')
            folder = str(s.get('folder') or '').strip()
            project = str(s.get('project') or '').strip()
            if not project and folder:
                project = folder.rstrip('/\\').replace('\\', '/').rsplit('/', 1)[-1]
        if not project and folder:
            project = folder.rstrip('/\\').replace('\\', '/').rsplit('/', 1)[-1]
        if not project:
            return {'ok': True, 'project': '', 'notes': [], 'offline': [], 'unsupported': []}

        snap = self.app.fleet.snapshot()['machines']
        group = self.app.feat.projects.project_of(machine, folder) if machine and folder else None
        copies = {}
        if group:
            # Worktrees share memory. Prefer the main checkout, then the newest copy.
            for copy in sorted(self.app.feat.projects.copies(group), key=lambda c: bool(c.get('worktree_of'))):
                copies.setdefault(copy['machine'], copy['folder'])
        targets, offline, unsupported = [], [], []
        for m in snap:
            n = m['name']
            if group and n not in copies:
                continue
            if n == exclude and not (n == machine and one('compare') == '1'):
                continue
            label = m.get('label') or n
            if scan_secret(label):
                label = 'Computer'
            if not m.get('online'):
                offline.append({'machine': n, 'label': label, 'reason': 'Offline'})
                continue
            feats = m.get('features') or []
            if feats and 'project_notes' not in feats:
                unsupported.append({'machine': n, 'label': label,
                                    'reason': 'Update Switchboard on this computer to view its project notes.'})
                continue
            targets.append((n, label))

        notes = []

        def ask(item):
            n, label = item
            try:
                local = copies.get(n, folder if n == machine else '')
                title = local.replace('\\', '/').rstrip('/').rsplit('/', 1)[-1] if group else project
                r = self.app._call(n, {'verb': 'project_notes', 'project': title, 'folder': local, 'exact': bool(group)}, timeout=12)
                if group and r.get('exact') is not True:
                    return n, label, [], 'unknown verb: exact project notes'
                rows = r.get('notes')
                if not isinstance(rows, list) or any(not isinstance(row, dict) for row in rows):
                    return n, label, [], 'Could not check the notes on this computer.'
                out = []
                for row in rows:
                    text = row.get('text') if isinstance(row.get('text'), str) else None
                    refused = row.get('refused') if isinstance(row.get('refused'), str) and row.get('refused') else None
                    if not refused and (text is None or not all(isinstance(row.get(k), str) and row[k].strip()
                                                               for k in ('agent', 'name'))):
                        return n, label, [], 'Could not check the notes on this computer.'
                    if any(scan_secret(row.get(k)) for k in ('title', 'name', 'agent', 'agent_label', 'refused')):
                        row = {}
                        refused = 'This note may contain a secret.'
                    if text is not None and not refused:
                        refused = scan_secret(text)
                    if refused:
                        text = None
                    out.append({
                        'machine': n,
                        'label': label,
                        'agent': str(row.get('agent') or 'claude'),
                        'agent_label': str(row.get('agent_label') or row.get('agent') or 'Agent'),
                        'name': str(row.get('name') or 'note.md'),
                        'title': str((not refused and row.get('title')) or row.get('name') or 'Note'),
                        'text': text,
                        'truncated': bool(row.get('truncated')),
                        'mtime': row.get('mtime'),
                        'refused': refused,
                    })
                return n, label, out, None
            except Exception as e:
                reason = 'unknown verb' if 'unknown verb' in str(e).lower() else 'Could not check notes on this computer.'
                return n, label, [], reason

        if targets:
            with concurrent.futures.ThreadPoolExecutor(max_workers=min(8, len(targets))) as ex:
                for n, label, out, err in ex.map(ask, targets):
                    if err:
                        if 'unknown verb' in err.lower():
                            unsupported.append({'machine': n, 'label': label,
                                                'reason': 'Update Switchboard on this computer to view its project notes.'})
                        else:
                            offline.append({'machine': n, 'label': label, 'reason': err})
                    else:
                        notes.extend(out)
        compare = machine and one('compare') == '1'
        # Save only explicit, reviewed versions. Keep conflicts as separate facts.
        legacy = 'name:' + project.casefold()
        scope_key = legacy
        if group:
            scope_key = 'group:' + str(group)
        elif machine and folder:
            scope_key = 'folder:' + _sha256(json.dumps([machine, folder]))
        with self.lock:
            self.mem.need()
            revision = self.state.get('revision', '0')
            saved = dict(self.state.get('notes', {}))
            removed = set(self.state.get('removed', []))
        for note in notes:
            if note['text'] and not note['truncated']:
                parts = [note['machine'], note['agent'], note['name'], note['text']]
                note['note_id'] = _sha256(json.dumps([scope_key, *parts]))
                if scope_key.startswith('folder:'):
                    # Keep old removals and avoid repeating a user-wide saved copy.
                    old_id = _sha256(json.dumps([legacy, *parts]))
                    if old_id in removed or saved.get(old_id, {}).get('scope') == 'user':
                        removed.add(note['note_id'])
        user_versions = {self._source_version(n) for n in saved.values() if n['scope'] == 'user'}
        notes = [n for n in notes if self._source_version(n) not in user_versions
                 and n.get('note_id') not in saved and n.get('note_id') not in removed
                 and self._project_version(scope_key, n) not in removed
                 and self._legacy_version(scope_key, n) not in removed and self._source_version(n) not in removed]
        local = []
        if compare:
            local = [n for n in notes if n['machine'] == machine]
            notes = [n for n in notes if n['machine'] != machine]
            by_name = {} if one('include_local') == '1' else {(n['agent'], n['name']): n for n in local}
            for note in notes:
                own = by_name.get((note['agent'], note['name']))
                if own and own['text'] is not None and note['text'] is not None:
                    if own['text'] != note['text'] or own['truncated'] or note['truncated']:
                        note['local_text'] = own['text']
                        note['local_truncated'] = own['truncated']
        for identity, entry in saved.items():
            if entry['scope'] == 'computer' and entry['machine'] != machine:
                continue
            if entry['scope'] != 'user' and entry['group'] != scope_key:
                continue
            if any(scan_secret(entry.get(k)) for k in ('name', 'agent', 'agent_label', 'title', 'text', 'label')):
                notes.append(dict(machine=entry['machine'], label='Computer', agent='unknown', agent_label='Agent',
                                  title='Hidden note', name='Note', text=None, truncated=False,
                                  refused='This note may contain a secret.', scope=entry['scope'], note_id=identity))
            else:
                notes.append(dict(entry, note_id=identity))
        if compare:
            # One comparison per distinct text, including local and saved versions.
            # Only a project copy may be replaced by a project choice.
            choices = {}
            for n in notes + local:
                if (n.get('scope') not in (None, 'project') or n.get('truncated')
                        or not all(isinstance(n.get(k), str) and n[k] for k in ('agent', 'text', 'note_id'))):
                    continue
                group_notes = choices.setdefault(n['name'], {})
                if n.get('scope') or n['text'] not in group_notes:
                    group_notes[n['text']] = n
            for group_notes in choices.values():
                if len(group_notes) < 2:
                    continue
                first, *others = group_notes.values()
                if first in local and one('include_local') != '1':
                    continue
                first['conflicts'] = []
                for n in others:
                    label = n['label']
                    if n['agent'] != first['agent']:
                        label += ', ' + str(n.get('agent_label') or n['agent'])
                    first['conflicts'].append(dict(note_id=n['note_id'], text=n['text'], label=label,
                                                   saved=bool(n.get('scope'))))
                if pairs is not None:
                    for n in others:
                        pairs[first['note_id'], n['note_id']] = first, n
                        pairs[n['note_id'], first['note_id']] = n, first
            if one('include_local') == '1':
                notes.extend(local)
        # A changed source and its reviewed copy remain independently selectable.
        versions = {}
        for n in notes:
            if n.get('note_id') and not n.get('truncated'):
                versions.setdefault((n['machine'], str(n.get('agent')), n['name']), set()).add(n['note_id'])
        for n in notes:
            if annotate and len(versions.get((n['machine'], str(n.get('agent')), n['name']), ())) > 1:
                prefix = 'Saved version' if n.get('scope') else 'Different version on computer'
                n['title'] = prefix + ': ' + str(n.get('title') or n['name'])
        for note in notes:
            stamp = note.get('mtime')
            if type(stamp) not in (float, int) or not -1e308 < stamp < 1e308:
                note['mtime'] = None
        notes.sort(key=lambda x: (0 if x['name'].upper() == 'MEMORY.MD' else 1, -(x.get('mtime') or 0), x['label'].lower()))
        return {'ok': True, 'project': project, 'notes': notes, 'offline': offline, 'unsupported': unsupported,
                'revision': revision, 'group': scope_key}

    def review_note(self, body, origin):
        self.app._by_person(origin)
        identity, action = body.get('note_id'), body.get('action')
        if not isinstance(identity, str) or not re.fullmatch('[a-f0-9]{64}', identity):
            raise self.HttpError(400, 'Open the project notes again.')
        if action in ('project', 'user', 'computer', 'choose'):
            if not isinstance(body.get('machine'), str) or body['machine'] not in self.app.fleet.machines:
                raise self.HttpError(400, 'Choose a listed computer.')
            query = {k: [body[k]] for k in ('machine', 'sid', 'folder', 'project') if isinstance(body.get(k), str)}
            if action == 'choose':
                pairs = {}
                current = self.project_notes(dict(query, compare=['1'], include_local=['1']), annotate=False, pairs=pairs)
                other = body.get('other_id')
                match, loser = pairs.get((identity, other), (None, None)) if isinstance(other, str) else (None, None)
            else:
                current = self.project_notes(dict(query, compare=['1'], include_local=['1']), annotate=False)
                match = next((n for n in current['notes'] if n.get('note_id') == identity and not n.get('scope')), None)
            if not match:
                raise self.HttpError(409, 'The note changed or is offline. Review it again.')
            if action == 'computer' and current['group'].startswith('folder:') and match['machine'] != body['machine']:
                raise self.HttpError(409, 'Link the project folders first so Switchboard knows which folder to use on the source computer.')
            entry = {k: match.get(k) for k in ('machine', 'label', 'agent', 'agent_label', 'name', 'title', 'text', 'mtime')}
            entry.update(scope='project' if action == 'choose' else action, group=current['group'], truncated=False)
        elif action not in ('remove', 'remove_source'):
            raise self.HttpError(400, 'Choose where the note belongs.')
        with self.lock:
            self.mem.need()
            if body.get('revision') != self.state.get('revision', '0'):
                raise self.HttpError(409, 'Someone changed the saved notes. Refresh and check again.')
            saved = dict(self.state.get('notes', {}))
            removed = set(self.state.get('removed', []))

            def forget_version(group, note):
                version = self._project_version(group, note)
                removed.add(version)
                for key, copy in list(saved.items()):
                    if (copy['scope'] == 'project' and copy['group'] == group
                            and self._project_version(group, copy) == version):
                        removed.add(key)
                        del saved[key]

            if action in ('remove', 'remove_source'):
                if identity not in saved:
                    raise self.HttpError(409, 'This copy was already removed.')
                forgotten = saved.pop(identity)
                source = forgotten['machine']
                if action == 'remove' and forgotten['scope'] == 'project':
                    forget_version(forgotten['group'], forgotten)
                removed.add(identity)
                if forgotten['scope'] == 'user':
                    removed.add(self._source_version(forgotten))
                if action == 'remove_source':
                    for copy in [forgotten] + [n for n in saved.values() if n['machine'] == source]:
                        removed.add(self._source_version(copy))
                        if copy['scope'] == 'project':
                            removed.add(self._project_version(copy['group'], copy))
                    removed.update(k for k, n in saved.items() if n['machine'] == source)
                    saved = {k: n for k, n in saved.items() if n['machine'] != source}
            else:
                if action == 'choose':
                    removed.add(other)
                    forget_version(current['group'], loser)
                saved[identity] = entry
            # One authority, no peer writes or offline replay. Forget private text in the backup too.
            with self.mem.change(lambda: self.state, fresh=True):
                self.state.update(notes=saved, revision=uuid.uuid4().hex, removed=sorted(removed))
        return {'ok': True}

    def get(self, path, query=None):
        if path == '/api/shared_files':
            return self.list_all()
        if path == '/api/project_notes':
            return self.project_notes(query or {})
        return None

    def post(self, path, body, origin='web'):
        if path == '/api/shared_files/note':
            return self.review_note(body, origin)
        if path == '/api/shared_files/mode':
            return self.set_mode(body, origin)
        if path == '/api/shared_files/diff':
            return self.diff(body)
        if path == '/api/shared_files/apply':
            return self.apply(body, origin)
        if path == '/api/shared_files/undo':
            return self.undo(body, origin)
        return None
