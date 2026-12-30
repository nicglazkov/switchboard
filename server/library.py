"""The tool library (docs/specs/2026-10-13-tool-library.md): every version of every tool, which machines have which,
the tools every new chat gets, and each chat's own list. A tool is a Claude Code plugin folder sent as a tar.gz; it is
checked here before it is kept, and the machines check it again before they unpack it. Secrets never come here: each
machine keeps its own in its keychain, and only their names travel.

server.App owns one Library through Features and calls: plan_tools() when a job is submitted, ready() just before a
job reaches its machine, job_done() when it finishes, decorate() on /api/sessions, after_poll() from the poller, and
get()/post() for the /api/library routes."""
import base64, hashlib, io, json, re, shutil, tarfile, threading, time, traceback, uuid, zlib
from pathlib import Path

import durable

TOOL_RE = re.compile(r'[a-z0-9][a-z0-9-]{0,39}')
SECRET_NAME_RE = re.compile(r'[A-Za-z_][A-Za-z0-9_]{0,63}')
SID_RE = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
UPLOAD_ID = re.compile(r'[0-9a-f]{32}')
HEX64_RE = re.compile(r'[0-9a-f]{64}')
BUNDLE_MAX = 25 * 1024 * 1024          # the same caps as the agent (sb.py BUNDLE_*)
BUNDLE_UNPACKED_MAX = 100 * 1024 * 1024
BUNDLE_FILES_MAX = 4000
BUNDLE_META_MAX = 256 * 1024
PUSH_CHUNK_NODE = 1024 * 1024          # as server.UPLOAD_CHUNK_*: a hub link takes 2 MB a request, base64 adds a third
PUSH_CHUNK_SSH = 6 * 1024 * 1024
TOOLS_MAX = 32                         # on one chat
STATE_EVERY = 300                      # a machine's library_state is asked again at most this often by the poller
UPLOAD_KEEP = 3600                     # a publish that never sent its last chunk is dropped after an hour
CHATS_KEEP = 3000
BRIEF_MAX = 4000
WHEN_MAX = 300                         # the "when to use it" hint a chat's catalog shows
TOOL_NAME_ERR = 'A tool name is 1 to 40 lowercase letters, digits and dashes, starting with a letter or digit.'
NEW_TOOL_PROMPT = """Build a Claude Code tool named "{tool}" for Switchboard's tool library, here in this folder.

What it should do: {brief}

Lay this folder out as a Claude Code plugin folder:
- .claude-plugin/plugin.json: {{"name": "{tool}", "description": "<one line>", "version": "1"}}
- skills/<skill name>/SKILL.md, plus any scripts or CLIs the skill runs, for skills
- .mcp.json: {{"mcpServers": {{...}}}} for MCP servers; write paths inside this folder as ${{CLAUDE_PLUGIN_ROOT}}/...
- files/: anything else an MCP server needs

If it needs API keys or other secrets, never write their values anywhere. List their names in
.claude-plugin/switchboard.json as {{"description": "<one line>", "secrets": [{{"name": "API_KEY", "about": "<what it is>"}}],
"mode": "local"}} and read them from the environment. Prefer an MCP server for anything that needs a secret: a skill's
scripts run through Bash, where a secret could be read.

Test it here. When it works, call the switchboard MCP's publish_tool with path "." and tool "{tool}"."""


def log(msg):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), msg, flush=True)


LATE_WAITS = (0.2, 0.5, 1, 2, 3)  # how long a start waits for a library.json that will not open


def ck(machine, sid):
    return f'{machine}/{sid}'


def valid_tool(s):
    return isinstance(s, str) and TOOL_RE.fullmatch(s) is not None


def tool_slug(s):
    """The agent's tool_slug: a tool name from a skill folder or an MCP server's name."""
    t = re.sub(r'-{2,}', '-', re.sub(r'[^a-z0-9]+', '-', str(s or '').lower())).strip('-')[:40].strip('-')
    return t or 'tool'


# ---- bundles: the agent's bundle_info, kept the same by a test (tests/test_library.py)
def _member_parts(name):
    if not isinstance(name, str) or not name or '\x00' in name or '\\' in name or name.startswith('/') or re.match(r'^[A-Za-z]:', name):
        return None
    parts = [p for p in name.split('/') if p not in ('', '.')]
    if not parts or '..' in parts:
        return None
    return parts


def _read_meta(tf, m):
    if m.size > BUNDLE_META_MAX:
        raise ValueError(f'{m.name} is too big.')
    try:
        d = json.loads(tf.extractfile(m).read().decode('utf-8'))
    except (ValueError, RecursionError):
        raise ValueError(f'{m.name} isn\'t valid JSON.')
    if not isinstance(d, dict):
        raise ValueError(f'{m.name} must be a JSON object.')
    return d


def check_secrets(v):
    if v is None:
        return []
    if not isinstance(v, list) or len(v) > 32:
        raise ValueError('secrets must be a list of up to 32 {"name", "about"}')
    out = []
    for s in v:
        name = s.get('name') if isinstance(s, dict) else s
        if not isinstance(name, str) or not SECRET_NAME_RE.fullmatch(name):
            raise ValueError('A secret name can only use letters, digits and _ (like WEB_FETCH_KEY).')
        about = s.get('about') if isinstance(s, dict) else ''
        if name not in [x['name'] for x in out]:
            out.append({'name': name, 'about': str(about or '')[:300]})
    return out


def _gunzip_capped(data):
    """The tar inside a bundle, refused once it passes the unpacked cap. tarfile reads a PAX or long-name header
    whole before any file size is counted, so a few hundred KB of gzip could otherwise ask for gigabytes."""
    cap = BUNDLE_UNPACKED_MAX + BUNDLE_FILES_MAX * 2048 + 1024 * 1024
    out, size, rest, members = [], 0, bytes(data), 0
    while rest:
        members += 1
        if members > 64:
            raise ValueError('Too many gzip members in the bundle.')
        d = zlib.decompressobj(16 + zlib.MAX_WBITS)
        chunk = d.decompress(rest, cap - size + 1)
        size += len(chunk)
        out.append(chunk)
        if size > cap or d.unconsumed_tail:
            raise ValueError(f'The tool unpacks to over {BUNDLE_UNPACKED_MAX // (1024 * 1024)} MB.')
        if not d.eof:
            raise EOFError('truncated gzip')
        rest = d.unused_data.lstrip(b'\x00')  # gzip allows zero padding after a member
    return b''.join(out)


def check_bundle(data, tool=None):
    """What a bundle holds, once it is known to be safe: plain files and folders only, every path inside the tool
    folder, under the caps, with a plugin.json naming the tool and at least one skill or MCP server."""
    if not isinstance(data, (bytes, bytearray)) or not data:
        raise ValueError('The bundle is empty.')
    if len(data) > BUNDLE_MAX:
        raise ValueError(f'The bundle is over {BUNDLE_MAX // (1024 * 1024)} MB.')
    seen, total, plugin, sbj, mcp, skills = set(), 0, None, {}, None, set()
    try:
        with tarfile.open(fileobj=io.BytesIO(_gunzip_capped(data)), mode='r:') as tf:
            for i, m in enumerate(tf):
                if i >= BUNDLE_FILES_MAX:
                    raise ValueError(f'The bundle has more than {BUNDLE_FILES_MAX} files.')
                parts = _member_parts(m.name)
                if parts is None:
                    raise ValueError(f'{m.name[:120]!r} points outside the tool folder.')
                if not (m.isfile() or m.isdir()):
                    raise ValueError(f'{m.name[:120]!r} is a link or a device. Tools can only hold plain files.')
                key = '/'.join(parts).lower()
                if key in seen:
                    raise ValueError(f'{m.name[:120]!r} is in the bundle twice.')
                seen.add(key)
                if m.isdir():
                    continue
                total += m.size
                if total > BUNDLE_UNPACKED_MAX:
                    raise ValueError(f'The tool unpacks to over {BUNDLE_UNPACKED_MAX // (1024 * 1024)} MB.')
                path = '/'.join(parts)
                if path == '.claude-plugin/plugin.json':
                    plugin = _read_meta(tf, m)
                elif path == '.claude-plugin/switchboard.json':
                    sbj = _read_meta(tf, m)
                elif path == '.mcp.json':
                    mcp = _read_meta(tf, m)
                elif len(parts) == 3 and parts[0] == 'skills' and parts[2] == 'SKILL.md':
                    skills.add(parts[1])
    except (tarfile.TarError, EOFError, zlib.error, OSError):
        raise ValueError("That's not a tar.gz bundle.")
    if plugin is None:
        raise ValueError('The bundle has no .claude-plugin/plugin.json.')
    name = plugin.get('name')
    if not valid_tool(name):
        raise ValueError(f'plugin.json: {TOOL_NAME_ERR}')
    if tool is not None and name != tool:
        raise ValueError(f'plugin.json names the tool {name!r}, not {tool!r}.')
    mode = sbj.get('mode') or 'local'
    if mode != 'local':
        raise ValueError('Only local tools can be published for now.')
    kinds = (['skill'] if skills else []) + (['mcp'] if mcp is not None and isinstance(mcp.get('mcpServers'), dict) and mcp['mcpServers'] else [])
    if not kinds:
        raise ValueError('The tool has no skills/<name>/SKILL.md and no .mcp.json servers, so a chat would get nothing.')
    if mcp is not None and not isinstance(mcp.get('mcpServers'), dict):
        raise ValueError('.mcp.json needs {"mcpServers": {...}}.')
    secrets = check_secrets(sbj.get('secrets'))
    desc = sbj.get('description') or plugin.get('description') or ''
    return {'name': name, 'description': str(desc)[:500], 'kinds': kinds, 'mode': mode, 'secrets': secrets,
            'skill_secrets': 'skill' in kinds and bool(secrets), 'skills': sorted(skills),
            'servers': sorted(mcp['mcpServers']) if 'mcp' in kinds else [], 'files': len(seen), 'unpacked': total}


class Library:
    def __init__(self, app, http_error, background=None):
        self.app, self.HttpError = app, http_error
        self.root = Path(app.state_dir) / 'library'
        self.file = Path(app.state_dir) / 'library.json'
        self.state_file = Path(app.state_dir) / 'library_state.json'
        self.lock = threading.RLock()
        self.push_locks, self.refreshing, self.errors = {}, set(), {}
        self.background = background or (lambda fn: threading.Thread(target=fn, daemon=True).start())
        self._waiting = []  # jobs that ended while library.json would not open: what they say is kept once it does
        self.mem = durable.Memory(self.file, self._take)
        self.mem.open()
        self.states, self.states_mem = {}, durable.Memory(self.state_file, self._take_states)  # machine -> its last library_state answer, kept for when it is offline
        self.states_mem.open()

    # ---- the store
    def _take_states(self, d, status):
        self.states = {k: v for k, v in (d or {}).items() if isinstance(v, dict)}

    def _take(self, d, status):
        """library.json. One that cannot be read is not an empty library: taken for one, every machine would be told
        to drop every tool. It is put aside (library.json.bad-<time>) and its last good copy is used (durable.load).
        With no good copy the library starts empty, and until a readable library.json is back and the server starts
        again, nothing is dropped from any machine. Nor while it is there and will not open (durable.Memory)."""
        # (library.json.bad: where a server from before durable.load put it. Nobody has looked at it yet.)
        if status is not None:  # (None: a change was taken back, and the library is as lost as it was)
            self.broken = not self.mem.loaded or status == durable.BROKEN or (status == durable.ABSENT and self.file.with_name(self.file.name + '.bad').exists())
        if self.mem.late:
            pass  # said the first time
        elif status == durable.RECOVERED:
            log('library: library.json could not be read, so its last good copy is in use')
        elif status == durable.BROKEN:
            log("library: library.json could not be read and has no good copy, so no computer's tools are touched")
        if d is None:
            d = {}
        d['tools'] = d.get('tools') if isinstance(d.get('tools'), dict) else {}
        d['defaults'] = [t for t in d.get('defaults') or [] if t in d['tools']] if isinstance(d.get('defaults'), list) else []
        d['deleted'] = [t for t in d.get('deleted') or [] if valid_tool(t) and t not in d['tools']][-500:] if isinstance(d.get('deleted'), list) else []
        # modes: {machine/sid: 'auto'} for chats whose tools are picked at launch. drops: {machine: tools to take off it}
        for k in ('machines', 'chats', 'modes', 'drops'):
            d[k] = d.get(k) if isinstance(d.get(k), dict) else {}
        self.d = d
        if self.mem.loaded and self._waiting:
            waiting, self._waiting = self._waiting, []
            for job in waiting:
                self.job_done(job)

    def _held(self):  # caller holds lock
        if len(self.d['chats']) > CHATS_KEEP:
            for k in list(self.d['chats'])[:len(self.d['chats']) - CHATS_KEEP]:
                del self.d['chats'][k]
                self.d['modes'].pop(k, None)
        return self.d

    def _save(self):  # caller holds lock
        """For what the server notes by itself. What a person changes goes through _change."""
        try:
            self.mem.save(self._held(), fresh=True)
        except OSError:
            log('could not save library.json: ' + traceback.format_exc(limit=1))

    def _change(self):  # caller holds lock
        """Around a change someone asked for (durable.Memory.change). fresh: the copy beside it is of this save, so a tool
        that was deleted, or taken off a machine, never comes back from the copy. A library that was lost starts over with
        what is published next, and the lost file stays beside it; `broken` keeps every machine's tools."""
        return self.mem.change(self._held, fresh=True)

    def _bundle(self, tool, v):
        return self.root / tool / f'{v}.tar.gz'

    def _err(self, code, msg):
        return self.HttpError(code, msg)

    def tool_name(self, v):
        if not valid_tool(v):
            raise self._err(400, TOOL_NAME_ERR)
        return v

    def known(self, v):
        self.tool_name(v)
        if v not in self.d['tools']:
            with self.lock:
                self.mem.need()  # (it may only not be known now)
                if v not in self.d['tools']:
                    raise self._err(404, f"There's no tool {v} in the library.")
        return v

    def check_tools(self, v):
        """A tool list from a request: known names, each once; or "auto" (plan_tools picks them at submit)."""
        if v is None:
            return []
        if v == 'auto':
            return 'auto'
        if not isinstance(v, list) or len(v) > TOOLS_MAX:
            raise self._err(400, f'tools must be a list of up to {TOOLS_MAX} tool names')
        return list(dict.fromkeys(self.known(t) for t in v))

    def _label(self, name):
        return self.app._label(name)

    def has_feature(self, name):
        return 'library' in ((self.app.fleet.state.get(name) or {}).get('features') or [])

    def _ready(self, name):
        """The machine is online and its agent knows the library, or an HttpError that says what to do."""
        st, label = self.app.fleet.state.get(name) or {}, self._label(name)
        if not st.get('online'):
            raise self._err(409, f'{label} is offline. Try again once it is back.')
        if not self.has_feature(name):
            raise self._err(409, f'Update Switchboard on {label} to use the tool library.')
        return name

    def tools_meta(self, tools):
        """What a chat's catalog says about each tool (agent: tools_catalog)."""
        with self.lock:
            out = {}
            for n in tools or []:
                t = self.d['tools'].get(n)
                if t:
                    out[n] = {'when': t.get('when') or t.get('description') or '', 'kinds': list(t.get('kinds') or []),
                              'latest': t.get('latest')}
            return out

    def store(self, blob, tool, by, note='', description=None, when=None):
        """Keep a checked bundle as the tool's next version and make it latest; the machines that have the tool get
        it in the background. The same bytes as the latest version add nothing."""
        try:
            info = check_bundle(blob, tool)
        except ValueError as e:
            raise self._err(400, str(e))
        sha = hashlib.sha256(blob).hexdigest()
        with self.lock:
            self.mem.need()
            t = self.d['tools'].get(tool) or {'description': '', 'versions': []}
            cur = next((x for x in t['versions'] if x.get('v') == t.get('latest')), None)
            if cur and cur.get('sha256') == sha:
                bundle = self._bundle(tool, cur['v'])
                if not bundle.is_file() or bundle.read_bytes() != blob:
                    bundle.parent.mkdir(parents=True, exist_ok=True)
                    durable.put(bundle, blob)
                return {'ok': True, 'tool': tool, 'version': cur['v'], 'same': True}
            v = max([x.get('v') or 0 for x in t['versions']] + [0]) + 1
            p = self._bundle(tool, v)
            p.parent.mkdir(parents=True, exist_ok=True)
            durable.put(p, blob, tmp=p.with_name(f'.{v}.{uuid.uuid4().hex}.tmp'))
            with self._change():
                t.update(description=(description or info['description'] or t.get('description') or '')[:500], kinds=info['kinds'],
                         mode=info['mode'], secrets=info['secrets'], skill_secrets=info['skill_secrets'], latest=v)
                t.setdefault('auto', True)
                if isinstance(when, str) and when.strip():
                    t['when'] = ' '.join(when.split())[:WHEN_MAX]
                t['versions'].append({'v': v, 'at': self.app.clock(), 'by': str(by or '')[:64], 'sha256': sha, 'size': len(blob),
                                      'note': str(note or '')[:500]})
                self.d['tools'][tool] = t
                if tool in self.d.get('deleted', ()):
                    self.d['deleted'].remove(tool)
        log(f'library: {tool} v{v} from {by}')
        self._push_all(tool)
        self.app.bump()
        return {'ok': True, 'tool': tool, 'version': v}

    def _connected(self, tool):
        return [m for m, ts in self.d['machines'].items() if tool in ts and m in self.app.fleet.machines]

    def _push_all(self, tool):
        """Every machine that has the tool gets its latest version; one that is offline gets it when it is back."""
        with self.lock:
            connected = self._connected(tool)
        for m in connected:
            if (self.app.fleet.state.get(m) or {}).get('online') and self.has_feature(m):
                self.background(lambda m=m: self._try(self._update_connected, m, tool))

    def _try(self, fn, *a):
        try:
            fn(*a)
        except Exception as e:
            log(f'library: {fn.__name__}{a}: {e}')

    # ---- moving bundles to and from the machines
    def _step(self, name):
        node = (self.app.fleet.machines.get(name) or {}).get('target', '').startswith('node:')
        return PUSH_CHUNK_NODE if node else PUSH_CHUNK_SSH

    def push(self, name, tool, refresh=True):
        """The tool's latest version to one machine (library_put, in chunks). Idempotent: the agent answers skipped
        when it already has that version with the same sha256, and makes it current."""
        with self.lock:
            t = self.d['tools'].get(tool)
            v = t and t.get('latest')
            expected = next((x.get('sha256') for x in t['versions'] if x.get('v') == v), None) if t else None
        if not v:
            raise self._err(404, f"There's no tool {tool} in the library.")
        try:
            data = self._bundle(tool, v).read_bytes()
        except OSError as e:
            log(f'library: {tool} v{v} cannot be read: {e}')
            raise self._err(500, "That tool's files are missing on the server. Publish it again.")
        sha, step = hashlib.sha256(data).hexdigest(), self._step(name)
        if sha != expected:
            raise self._err(500, "That tool's files have changed. Publish it again.")
        with self.lock:
            lk = self.push_locks.setdefault((name, tool), threading.RLock())
        try:
            with lk:
                for off in range(0, len(data), step):
                    r = self.app._call(name, {'verb': 'library_put', 'tool': tool, 'version': v, 'sha256': sha, 'offset': off,
                                              'size': len(data), 'done': off + step >= len(data),
                                              'data': base64.b64encode(data[off:off + step]).decode()}, timeout=90)
                    if r.get('skipped'):
                        break
        except self.HttpError as e:
            self.errors[(name, tool)] = str(e)[:300]
            raise
        self.errors.pop((name, tool), None)
        with self.lock:
            if self.states_mem.open():  # (else the computer says it, once it is asked)
                st = self.states.setdefault(name, {})
                st.setdefault('tools', {}).setdefault(tool, {})['installed'] = v
        if refresh:
            self._try(self.refresh, name)
        return v

    def refresh(self, name):
        """The machine's library_state, kept for /api/library (and for when it is offline)."""
        r = self.app._call(name, {'verb': 'library_state'}, timeout=30)
        with self.lock:
            rec = {'at': self.app.clock(), 'tools': r.get('tools') if isinstance(r.get('tools'), dict) else {},
                   'keychain': r.get('keychain'), 'warning': r.get('warning')}
            for tool, had in rec['tools'].items():
                # A send whose last answer was lost still worked: the computer has the version, so its error goes.
                latest = (self.d['tools'].get(tool) or {}).get('latest')
                if latest and isinstance(had, dict) and had.get('installed') == latest:
                    self.errors.pop((name, tool), None)
            if self.states_mem.open():  # (else not kept: it is asked again)
                self.states[name] = rec
                try:
                    self.states_mem.save(self.states)
                except OSError:
                    pass
        return rec

    def reconcile(self, name):
        """A machine that was away catches up: tools it should have get their latest version, and those disconnected or
        deleted here meanwhile are dropped. Any other tool it has stays: a server whose data folder is new knows none of
        them, and it would empty every computer the hub still has (#591)."""
        st = self.refresh(name)
        with self.lock:
            want = [t for t in self.d['machines'].get(name) or [] if t in self.d['tools']]
            latest = {t: self.d['tools'][t].get('latest') for t in want}
            drops = list(dict.fromkeys(list(self.d['drops'].get(name) or []) + list(self.d.get('deleted') or [])))
        for tool in drops:
            if self.broken:  # the list of tools was lost (_load): what a machine has stays where it is
                break
            if tool in want or tool not in (st.get('tools') or {}):
                self._dropped(name, tool)
            elif valid_tool(tool):
                self._try(self._drop, name, tool)
        for tool in want:
            if ((st.get('tools') or {}).get(tool) or {}).get('installed') != latest[tool]:
                self._try(self._update_connected, name, tool, False)

    def _update_connected(self, name, tool, refresh=True):
        # A queued publish can outlive a disconnect. Pick the version only
        # after earlier transfers and removals have finished.
        with self.lock:
            gate = self.push_locks.setdefault((name, tool), threading.RLock())
        with gate:
            with self.lock:
                if tool not in (self.d['machines'].get(name) or []):
                    return
            self.push(name, tool, refresh)

    def _drop(self, name, tool):
        with self.lock:
            gate = self.push_locks.setdefault((name, tool), threading.RLock())
        with gate:
            with self.lock:
                if tool in (self.d['machines'].get(name) or []):
                    return
            self.app._call(name, {'verb': 'library_drop', 'tool': tool}, timeout=60)
            with self.lock:
                ((self.states.get(name) or {}).get('tools') or {}).pop(tool, None)
            self._dropped(name, tool)

    def _to_drop(self, name, tool):  # caller holds lock, inside _change
        if tool not in self.d['drops'].setdefault(name, []):
            self.d['drops'][name].append(tool)

    def _dropped(self, name, tool):
        with self.lock:
            if self.mem.open() and tool in (self.d['drops'].get(name) or []):
                self.d['drops'][name].remove(tool)
                self._save()

    def after_poll(self):
        """Every online machine with the library is asked what it has at most every STATE_EVERY seconds."""
        now = self.app.clock()
        with self.lock:
            if not all([self.mem.open(), self.states_mem.open()]):
                return  # they are asked once both files open
        for name in list(self.app.fleet.machines):
            st = self.app.fleet.state.get(name) or {}
            if not st.get('online') or not self.has_feature(name) or name in self.refreshing:
                continue
            if now - ((self.states.get(name) or {}).get('at') or 0) < STATE_EVERY:
                continue
            self.refreshing.add(name)

            def run(name=name):
                try:
                    self.reconcile(name)
                except Exception as e:
                    log(f'library: {name}: {e}')
                finally:
                    self.refreshing.discard(name)
            self.background(run)

    # ---- chats: what a start, resume or relaunch carries, and what a finished job records
    def plan_tools(self, kind, machine, plan):
        """At submit: the job's plan gets the tool list its chat starts with. New chats (start, fresh) get the
        defaults too; resume, relaunch, fresh, compact and continue carry the chat's recorded list. While library.json
        would not open the list isn't known: ready() picks it, just before the job goes out."""
        with self.lock:
            if self.mem.open():
                return self._pick(kind, machine, plan)
            plan['tools_wait'] = [kind, machine]
        return plan

    def _pick(self, kind, machine, plan):
        with self.lock:
            defaults = [t for t in self.d['defaults'] if t in self.d['tools']]
            chats = self.d['chats']
            req = plan.get('req') or {}
            auto = list(dict.fromkeys(sorted(n for n, t in self.d['tools'].items() if t.get('auto') is not False) + defaults))
            if kind in ('start', 'handover'):
                if plan.get('tools') == 'auto':  # picked now from the library as it is; the machine drops what lacks a key
                    plan['tools'], plan['tools_asked'], plan['tools_mode'] = auto, [], 'auto'
                else:
                    asked = [t for t in plan.get('tools') or [] if t in self.d['tools']]
                    plan['tools'], plan['tools_asked'] = list(dict.fromkeys(asked + defaults)), asked
            elif kind in ('resume', 'fresh', 'relaunch', 'message', 'compact') and isinstance(req.get('sid'), str):
                key = ck(machine, req['sid'])
                rec = chats.get(key)
                if self.d['modes'].get(key) == 'auto':  # an auto chat gets the library as it is now
                    rec, plan['tools_mode'] = auto, 'auto'
                if kind == 'fresh' and (rec or defaults):
                    rec = list(dict.fromkeys((rec or []) + defaults))
                if rec is not None:
                    plan['tools'] = [t for t in rec if t in self.d['tools']]
            elif kind == 'continue' and isinstance(plan.get('sid'), str):
                key = ck(plan.get('src'), plan['sid'])
                rec = chats.get(key)
                if self.d['modes'].get(key) == 'auto':
                    rec, plan['tools_mode'] = auto, 'auto'
                if rec is not None:
                    plan['tools'] = [t for t in rec if t in self.d['tools']]
        return plan

    def _late(self, plan, jid):
        """The list of a job that was submitted while library.json would not open. It waits a moment for the file. If that
        stays shut, a chat that goes on keeps its own list (its computer knows it), and a new one gets what the older copy
        names. Neither is written down then (job_done)."""
        for wait in LATE_WAITS:
            with self.lock:
                if self.mem.open():
                    break
            self.app.sleep(wait)
        with self.lock:
            known, (kind, machine) = self.mem.open(), plan['tools_wait']
            if known or kind in ('start', 'continue', 'handover'):
                self._pick(kind, machine, plan)
        if known:
            plan.pop('tools_wait')
            if jid:
                self.app._set(jid, plan=dict(plan))

    def ready(self, name, plan, req, jid=None):
        """Just before the job reaches its machine: tools it does not have yet are pushed first, and the request
        carries the list. An agent without the library gets nothing extra, unless tools were asked for by name."""
        if plan.get('tools_wait') and req.get('verb') in ('start', 'resume', 'fresh', 'compact'):
            self._late(plan, jid)
        tools = plan.get('tools')
        if tools is None or req.get('verb') not in ('start', 'resume', 'fresh', 'compact'):
            return req
        if not self.has_feature(name):
            if plan.get('tools_asked'):
                raise self._err(409, f'Update Switchboard on {self._label(name)} to use tools from the library.')
            return req
        for tool in tools:
            with self.lock:
                have = ((self.states.get(name) or {}).get('tools') or {}).get(tool) or {}
                latest = (self.d['tools'].get(tool) or {}).get('latest')
                fresh = tool in (self.d['machines'].get(name) or []) and have.get('installed') == latest
            if fresh:
                continue
            try:
                with self.lock:
                    gate = self.push_locks.setdefault((name, tool), threading.RLock())
                with gate:
                    self.push(name, tool, refresh=False)
                    self._connect_record(name, tool)
            except (self.HttpError, OSError) as e:  # the chat still starts; the agent names what it could not find
                log(f'library: {tool} to {name} before a start: {e}')
        out = dict(req, tools=list(tools), tools_meta=self.tools_meta(tools))
        if plan.get('tools_mode') == 'auto':
            out['tools_mode'] = 'auto'
        return out

    def _connect_record(self, name, tool):
        with self.lock:
            self.mem.need()
            if tool not in self.d['tools']:
                raise self._err(409, 'This tool was deleted while it was being sent.')
            drop = tool in (self.d['drops'].get(name) or [])
            if drop or tool not in self.d['machines'].get(name, []):
                with self._change():
                    if tool not in self.d['machines'].setdefault(name, []):
                        self.d['machines'][name].append(tool)
                    if drop:
                        self.d['drops'][name].remove(tool)

    def job_done(self, job):
        """A finished start, resume, fresh, relaunch, compact or continue: the new chat keeps the list it started with."""
        try:
            plan = job.get('plan') or {}
            tools, sid = plan.get('tools'), job.get('sid')
            if job.get('state') != 'done' or tools is None or plan.get('tools_wait') or not isinstance(sid, str) or not SID_RE.fullmatch(sid):
                return
            got = job.get('tools')  # what the machine attached (an auto chat leaves out tools that lack a key there)
            if isinstance(got, list) and all(valid_tool(t) for t in got):
                tools = got
            with self.lock:
                if not self.mem.open():
                    self._waiting = self._waiting[-199:] + [json.loads(json.dumps(job))]
                    return
                key = ck(job['machine'], sid)
                self.d['chats'].pop(key, None)  # newest last, so the oldest go first when the list is trimmed
                self.d['chats'][key] = list(tools)
                if plan.get('tools_mode') == 'auto':
                    self.d['modes'][key] = 'auto'
                else:
                    self.d['modes'].pop(key, None)
                self._save()
        except Exception:
            log('library job_done failed: ' + traceback.format_exc(limit=2))

    def decorate(self, snap):
        with self.lock:
            chats, modes = dict(self.d['chats']), dict(self.d['modes'])
        for m in snap['machines']:
            for s in (m.get('sessions') or []) + (m.get('replaced') or []):
                key = ck(m['name'], s.get('sid'))
                t = chats.get(key)
                if t:
                    s['tools'] = list(t)
                if t is not None:
                    s['tools_mode'] = 'auto' if modes.get(key) == 'auto' else 'pick'

    # ---- routes
    def view(self):
        with self.lock:
            self.mem.open()
            tools = [dict({k: t.get(k) for k in ('description', 'kinds', 'mode', 'secrets', 'skill_secrets', 'latest', 'versions')},
                          name=n, auto=t.get('auto') is not False, when=t.get('when') or '')
                     for n, t in sorted(self.d['tools'].items())]
            defaults = list(self.d['defaults'])
            conn = {m: set(ts) for m, ts in self.d['machines'].items()}
            states = json.loads(json.dumps(self.states))
            errors = dict(self.errors)
        machines, keychains = {}, {}
        for name in self.app.fleet.machines:
            has, cached = self.has_feature(name), states.get(name) or {}
            row = {}
            for t in tools:
                n = t['name']
                inst = (cached.get('tools') or {}).get(n) or {}
                err = errors.get((name, n)) or inst.get('error')
                if not has and n in conn.get(name, ()):
                    err = err or f'Update Switchboard on {self._label(name)} to use the tool library.'
                row[n] = {'connected': n in conn.get(name, ()), 'installed': inst.get('installed'),
                          'missing_secrets': list(inst.get('missing_secrets') or []), 'error': err}
            machines[name] = row
            if cached.get('keychain'):
                keychains[name] = {'kind': cached['keychain'], 'warning': cached.get('warning')}
        return {'ok': True, 'tools': tools, 'defaults': defaults, 'machines': machines, 'keychains': keychains}

    def sources(self, query):
        name = self.app._machine(((query or {}).get('machine') or [''])[0])
        self._ready(name)
        r = self.app._call(name, {'verb': 'library_sources'}, timeout=60)
        return {'ok': True, 'skills': r.get('skills') or [], 'mcp': r.get('mcp') or []}

    def import_(self, body):
        """Pack a skill or MCP server on its machine, pull it here in chunks and keep it as the tool's next version."""
        name = self._ready(self.app._machine(body))
        kind, source = body.get('kind'), body.get('source')
        if kind not in ('skill', 'mcp') or not isinstance(source, str) or not source or len(source) > 1024:
            raise self._err(400, 'Say what to import: kind "skill" or "mcp", and its source.')
        tool = self.tool_name(body['tool']) if body.get('tool') else tool_slug(source.replace('\\', '/').rstrip('/').rsplit('/', 1)[-1])
        desc = body.get('description') if isinstance(body.get('description'), str) else None
        req = {'verb': 'library_pack', 'kind': kind, 'source': source, 'tool': tool}
        if desc:
            req['description'] = desc[:500]
        if isinstance(body.get('scope'), str):
            req['scope'] = body['scope']
        r = self.app._call(name, req, timeout=120)
        size, sha, pid = r.get('size'), r.get('sha256'), r.get('id')
        if not isinstance(size, int) or not 0 < size <= BUNDLE_MAX or not isinstance(sha, str) or not isinstance(pid, str):
            raise self._err(502, f'{self._label(name)} sent back a pack that is too big or incomplete.')
        buf, step = bytearray(), self._step(name)
        while len(buf) < size:
            c = self.app._call(name, {'verb': 'library_chunk', 'id': pid, 'offset': len(buf), 'size': step}, timeout=90)
            try:
                part = base64.b64decode(c.get('data') or '', validate=True)
            except (ValueError, TypeError):
                raise self._err(502, f'{self._label(name)} sent back a damaged chunk.')
            if not part:
                break
            buf += part
            if len(buf) > size:
                break
        if len(buf) != size or hashlib.sha256(buf).hexdigest() != sha:
            raise self._err(502, f'The tool arrived from {self._label(name)} damaged. Try again.')
        return self.store(bytes(buf), tool, name, f'Imported from {self._label(name)}', desc)

    def publish(self, body):
        """POST /api/library/publish, from the publish_tool MCP tool: {upload, offset, data, done?}. The last chunk
        carries done: {tool, description?, note?, sha256, machine?} and answers {tool, version}."""
        uid, off = body.get('upload'), body.get('offset')
        if not isinstance(uid, str) or not UPLOAD_ID.fullmatch(uid):
            raise self._err(400, 'bad upload id')
        if not isinstance(off, int) or isinstance(off, bool) or off < 0:
            raise self._err(400, 'bad offset')
        try:
            data = base64.b64decode(body.get('data') or '', validate=True)
        except (ValueError, TypeError):
            raise self._err(400, 'bad data')
        d = self.root / '.uploads'
        d.mkdir(parents=True, exist_ok=True)
        part = d / f'{uid}.part'
        if off == 0:
            now = time.time()
            for old in d.glob('*.part'):
                try:
                    if old.stat().st_mtime < now - UPLOAD_KEEP:
                        old.unlink()
                except OSError:
                    pass
            part.write_bytes(data)
        else:
            if not part.is_file() or part.stat().st_size != off:
                raise self._err(400, 'The upload lost its place, so it stopped. Publish again.')
            with open(part, 'ab') as f:
                f.write(data)
        if part.stat().st_size > BUNDLE_MAX:
            part.unlink(missing_ok=True)
            raise self._err(413, f'A tool can be up to {BUNDLE_MAX // (1024 * 1024)} MB packed.')
        done = body.get('done')
        if done is None:
            return {'ok': True, 'have': part.stat().st_size}
        blob = part.read_bytes()
        part.unlink(missing_ok=True)
        if not isinstance(done, dict):
            raise self._err(400, 'done must say which tool this is')
        tool = self.tool_name(done.get('tool'))
        sha = done.get('sha256')
        if not isinstance(sha, str) or not HEX64_RE.fullmatch(sha) or hashlib.sha256(blob).hexdigest() != sha:
            raise self._err(400, 'The tool arrived damaged (sha256 differs). Publish again.')
        by = done.get('machine') if isinstance(done.get('machine'), str) and done['machine'] in self.app.fleet.machines else 'chat'
        desc = done.get('description') if isinstance(done.get('description'), str) else None
        note = done.get('note') if isinstance(done.get('note'), str) else ''
        when = done.get('when') if isinstance(done.get('when'), str) else None
        return self.store(blob, tool, by, note, desc, when)

    def connect(self, body):
        tool, name = self.known(body.get('tool')), self.app._machine(body)
        on = body.get('on')
        if not isinstance(on, bool):
            raise self._err(400, 'on must be true or false')
        if on:
            self._ready(name)
            with self.lock:
                gate = self.push_locks.setdefault((name, tool), threading.RLock())
            with gate:
                v = self.push(name, tool)
                self._connect_record(name, tool)
            self.app.bump()
            return {'ok': True, 'tool': tool, 'machine': name, 'connected': True, 'installed': v}
        with self.lock:
            with self._change():
                if tool in (self.d['machines'].get(name) or []):
                    self.d['machines'][name].remove(tool)
                self._to_drop(name, tool)
            self.errors.pop((name, tool), None)
        st = self.app.fleet.state.get(name) or {}
        if st.get('online') and self.has_feature(name):  # offline: dropped when it is back (reconcile)
            self._drop(name, tool)
        self.app.bump()
        return {'ok': True, 'tool': tool, 'machine': name, 'connected': False}

    def update(self, body):
        """POST /api/library/update {tool, auto?, when?, description?}: a tool's own settings, no new version."""
        tool = self.known(body.get('tool'))
        extra = set(body) - {'tool', 'auto', 'when', 'description'}
        if extra:
            raise self._err(400, f'Unknown field: {sorted(extra)[0]}.')
        if len(body) == 1:
            raise self._err(400, 'Nothing to change.')
        if 'auto' in body and not isinstance(body['auto'], bool):
            raise self._err(400, 'auto must be true or false')
        for k, cap in (('when', WHEN_MAX), ('description', 500)):
            if k in body and (not isinstance(body[k], str) or len(body[k]) > cap or any(ord(c) < 32 for c in body[k])):
                raise self._err(400, f'{k} is one line of text, up to {cap} characters.')
        with self.lock:
            t = self.d['tools'][tool]
            with self._change():
                if 'auto' in body:
                    t['auto'] = body['auto']
                if 'when' in body:
                    t['when'] = ' '.join(body['when'].split())
                if 'description' in body and body['description'].strip():
                    t['description'] = ' '.join(body['description'].split())
            out = {'ok': True, 'tool': tool, 'auto': t.get('auto') is not False, 'when': t.get('when') or '',
                   'description': t.get('description') or ''}
        self.app.bump()
        return out

    def defaults(self, body):
        tool, on = self.known(body.get('tool')), body.get('on')
        if not isinstance(on, bool):
            raise self._err(400, 'on must be true or false')
        with self.lock:
            ds = self.d['defaults']
            with self._change():
                if on and tool not in ds:
                    ds.append(tool)
                elif not on and tool in ds:
                    ds.remove(tool)
            out = list(ds)
        self.app.bump()
        return {'ok': True, 'defaults': out}

    def rollback(self, body):
        with self.lock:
            tool, v = self.known(body.get('tool')), body.get('version')
            t = self.d['tools'][tool]
            latest = t.get('latest')
            version = next((x for x in t['versions'] if x.get('v') == v), None)
            if type(v) is not int or not version or not self._bundle(tool, v).is_file():
                raise self._err(400, f'{tool} has no version {v}.')
        try:
            blob = self._bundle(tool, v).read_bytes()
            if hashlib.sha256(blob).hexdigest() != version.get('sha256'):
                raise ValueError
            info = check_bundle(blob, tool)
        except (OSError, ValueError):
            raise self._err(409, 'That version could not be read. Publish it again.')
        with self.lock:
            if self.d['tools'].get(tool) is not t or t.get('latest') != latest:
                raise self._err(409, 'The tool changed. Refresh the library.')
            with self._change():
                t.update(latest=v, kinds=info['kinds'], mode=info['mode'], secrets=info['secrets'],
                         skill_secrets=info['skill_secrets'])
        log(f'library: {tool} rolled back to v{v}')
        self._push_all(tool)
        self.app.bump()
        return {'ok': True, 'tool': tool, 'latest': v}

    def delete(self, body):
        tool = self.known(body.get('tool'))
        with self.lock:
            had = self._connected(tool)
            with self._change():
                del self.d['tools'][tool]
                deleted = self.d.setdefault('deleted', [])
                if tool not in deleted:
                    deleted.append(tool)
                    del deleted[:-500]
                for m in had:
                    self._to_drop(m, tool)
                if tool in self.d['defaults']:
                    self.d['defaults'].remove(tool)
                for ts in list(self.d['machines'].values()) + list(self.d['chats'].values()):
                    if tool in ts:
                        ts.remove(tool)
            for k in [k for k, e in self.errors.items() if k[1] == tool]:
                del self.errors[k]
            shutil.rmtree(self.root / tool, ignore_errors=True)
        for m in had:
            if (self.app.fleet.state.get(m) or {}).get('online') and self.has_feature(m):
                self.background(lambda m=m: self._try(self._drop, m, tool))
        log(f'library: {tool} deleted')
        self.app.bump()
        return {'ok': True, 'tool': tool}

    def attach(self, body):
        """A chat's tool list. Nothing restarts here: the client relaunches the chat after warning about context."""
        name, sid = self.app._machine(body), body.get('sid')
        if not isinstance(sid, str) or not SID_RE.fullmatch(sid):
            raise self._err(400, 'bad session id')
        tools = self.check_tools(body.get('tools'))
        if tools == 'auto':
            raise self._err(400, 'tools must be a list of tool names')
        if tools and not self.has_feature(name):
            raise self._err(409, f'Update Switchboard on {self._label(name)} to use tools from the library.')
        with self.lock:
            with self._change():
                self.d['chats'].pop(ck(name, sid), None)
                self.d['chats'][ck(name, sid)] = tools
                self.d['modes'].pop(ck(name, sid), None)  # picked by hand: no longer auto
        self.app.bump()
        return {'ok': True, 'machine': name, 'sid': sid, 'tools': tools}

    def new(self, body):
        """A chat that builds a tool in <Claude folder>/library-src/<tool> and publishes it with publish_tool."""
        name, tool, brief = self._ready(self.app._machine(body)), self.tool_name(body.get('tool')), body.get('brief')
        if not isinstance(brief, str) or not brief.strip():
            raise self._err(400, 'Say what the tool should do.')
        if len(brief) > BRIEF_MAX:
            raise self._err(400, f'The description is too long (at most {BRIEF_MAX} characters).')
        folder = f'library-src/{tool}'
        req = {'verb': 'start', 'folder': folder, 'prompt': NEW_TOOL_PROMPT.format(tool=tool, brief=brief.strip()),
               'mode': 'normal', 'name': f'New tool {tool}'}
        return self.app._submit('start', name, {'req': req, 'mkdir': folder}, f'New tool {tool}')

    def get(self, path, query=None):
        if path == '/api/library':
            return self.view()
        if path == '/api/library/sources':
            return self.sources(query)
        return None

    def post(self, path, body):
        routes = {'/api/library/import': self.import_, '/api/library/publish': self.publish, '/api/library/connect': self.connect,
                  '/api/library/defaults': self.defaults, '/api/library/rollback': self.rollback, '/api/library/delete': self.delete,
                  '/api/library/attach': self.attach, '/api/library/new': self.new, '/api/library/update': self.update}
        fn = routes.get(path)
        if fn:
            with self.lock:
                self.mem.need()  # before anything is sent to a computer
        return fn(body) if fn else None
