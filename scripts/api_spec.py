#!/usr/bin/env python3
"""Extract and verify the Switchboard HTTP API contract from server code (#211).

Usage:
  python3 scripts/api_spec.py --write   # regenerate docs/api/schema.json and docs/api/fixtures.json
  python3 scripts/api_spec.py --check   # verify code, schema, fixtures, and Rust/Swift/Kotlin types match
"""
import argparse, json, os, re, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SERVER_DIR = ROOT / 'server'
SCHEMA_PATH = ROOT / 'docs' / 'api' / 'schema.json'
FIXTURES_PATH = ROOT / 'docs' / 'api' / 'fixtures.json'

# Route extraction patterns over server/*.py.
_TUPLE_LIT_RE = re.compile(r"""path\s+in\s*\(([^)]+)\)""")
_FULLMATCH_RE = re.compile(r"""re\.fullmatch\(\s*rf?['"](/api/[^'"]+)['"]""")
_START_ROUTE_RE = re.compile(r"""path\.startswith\(\s*['"](/api/[a-zA-Z0-9_/-]+)['"]""")


def _normalize_regex_route(pat):
    """Turn a server regex route pattern into a readable parameterized path pattern."""
    p = pat.replace('({SID})', '<sid>').replace('(r-[0-9a-f]{12})', '<run>')
    p = p.replace('([a-z0-9]+)', '<id>')
    p = p.replace('([0-9a-f-]{36})', '<sid>')
    p = p.replace('([a-z0-9-]+)', '<job>')
    p = p.replace('(d-[0-9a-f]{12})', '<did>')
    p = p.replace('(q-[0-9a-f]{12})', '<qid>')
    p = p.replace('(m-[0-9a-f]{12})', '<mid>')
    p = p.replace('(sch-[0-9a-f]{12})', '<sch>')
    return p


def _expand_alternatives(path):
    """Expand a single parenthesized alternation like /api/machines/<id>/(folders|mcp|caps)."""
    if path.endswith('(/file)?'):
        return [path[:-8], path[:-8] + '/file']
    m = re.search(r'\(([a-z0-9_|]+)\)', path)
    if not m:
        return [path]
    out = []
    for alt in m.group(1).split('|'):
        out.extend(_expand_alternatives(path[:m.start()] + alt + path[m.end():]))
    return out


def extract_routes():
    """Extract all /api/* routes handled by server/*.py, keyed by path -> source files."""
    found = {}
    for py in sorted(SERVER_DIR.glob('*.py')):
        text = py.read_text(encoding='utf-8')
        for route in re.findall(r"['\"](/api/[a-zA-Z0-9_./-]+)['\"]\s*:\s*self\.\w+", text):
            found.setdefault(route, set()).add(py.name)
        # Match literal route comparisons: path == '/api/...'
        for m in re.finditer(r"""path\s*==\s*['"](/api/[a-zA-Z0-9_./-]+)['"]""", text):
            found.setdefault(m.group(1), set()).add(py.name)
        # Match tuple route checks: path in ('/api/a', '/api/b')
        for m in _TUPLE_LIT_RE.finditer(text):
            for s in re.findall(r"""['"](/api/[a-zA-Z0-9_./-]+)['"]""", m.group(1)):
                found.setdefault(s, set()).add(py.name)
        # Match regex routes: re.fullmatch(r'/api/...', path)
        for m in _FULLMATCH_RE.finditer(text):
            norm = _normalize_regex_route(m.group(1))
            for exp in _expand_alternatives(norm):
                found.setdefault(exp, set()).add(py.name)
        # Match explicit startswith routes in sub-modules (changes, library, etc.)
        for m in _START_ROUTE_RE.finditer(text):
            p = m.group(1).rstrip('/')
            if p in ('/api/changes', '/api/pr'):
                found.setdefault(p + '/<id>/<sid>', set()).add(py.name)
    return {k: sorted(v) for k, v in sorted(found.items())}


def _type_tag(val):
    if val is None:
        return 'null'
    if isinstance(val, bool):
        return 'bool'
    if isinstance(val, int):
        return 'int'
    if isinstance(val, float):
        return 'float'
    if isinstance(val, str):
        return 'str'
    if isinstance(val, list):
        return 'list'
    if isinstance(val, dict):
        return 'object'
    return type(val).__name__


def probe_live_replies():
    """Run an in-process server.App with stand-ins and capture real top-level field schemas."""
    from unittest.mock import patch
    with tempfile.TemporaryDirectory(prefix='sb-apispec-') as tmp:
        with patch.dict(os.environ, HOME=tmp, USERPROFILE=tmp, SWITCHBOARD_HUB_URL='http://127.0.0.1:1',
                        SWITCHBOARD_NODE_CONTROL='http://127.0.0.1:1'):
            return _probe(Path(tmp))


def _probe(tmp):
    sys.path.insert(0, str(SERVER_DIR))
    import fleet, server  # noqa: E402

    mach = [
        {'name': 'studio', 'label': 'Studio', 'target': 'me@studio'},
        {'name': 'laptop', 'label': 'Laptop', 'target': 'me@laptop'},
    ]
    sid = '11111111-2222-3333-4444-555555555555'

    def rpc(target, req, timeout):
        name = 'studio' if 'studio' in target else 'laptop'
        v = req['verb']
        if v == 'list':
            sessions = [{
                'sid': sid, 'name': 'Fix parser', 'folder': 'switchboard', 'project': 'switchboard',
                'status': 'idle', 'state': 'idle', 'alive': True, 'agent': 'claude', 'account': 'default',
                'mtime': 1700000000.0, 'active': 1700000000.0, 'ctx': 12000, 'model': 'claude-opus-4-6',
            }] if name == 'studio' else []
            return {'ok': True, 'sessions': sessions, 'os': 'mac', 'features': ['flags', 'places', 'shared_files', 'project_notes', 'transcript', 'answer', 'files']}
        if v == 'transcript':
            return build_fixtures()['transcript']
        if v == 'asks':
            return dict(ok=True, asks=[], past=[], sid=sid)
        if v == 'places':
            return dict(ok=True, places=[], roam=True, os='mac')
        if v == 'folders':
            return dict(ok=True, folders=[], root='Work')
        if v == 'files':
            return dict(ok=True, folder='', root='Work', shown='Work', trust='yes', files=[], dirs=[], more=False)
        if v == 'caps':
            return {'ok': True, 'caps': {'os': 'mac', 'ram_gb': 64, 'ram_free_gb': 28.0, 'tools': {}, 'repos': ['switchboard']}}
        if v == 'sync_files_list':
            return {'ok': True, 'files': [{'id': 'claude:CLAUDE.md', 'exists': True, 'text': '# Notes\n', 'size': 8, 'mtime': 1700000000.0}]}
        if v == 'project_notes':
            return {'ok': True, 'project': req.get('project', ''), 'notes': []}
        return {'ok': True}

    state_dir, cfg_dir = tmp / 'state', tmp / 'cfg'
    state_dir.mkdir()
    cfg_dir.mkdir()
    (cfg_dir / 'caps.json').write_text(json.dumps({'studio': True, 'laptop': True}), encoding='utf-8')
    app = server.App(fleet.Fleet(mach, rpc), state_dir=state_dir, web_dir=state_dir, sleep=lambda s: None,
                     poll_every=0, retry_waits=(0, 0), cfg_dir=cfg_dir)
    app.fleet.poll()
    app.feat.auto.refresh(app.fleet.snapshot()['machines'], wait=2)

    probes = [
        ('GET /api/sessions', lambda: app.get('/api/sessions')),
        ('GET /api/summary', lambda: app.get('/api/summary')),
        ('GET /api/machines', lambda: app.get('/api/machines')),
        ('GET /api/models', lambda: app.get('/api/models')),
        ('GET /api/prefs', lambda: app.get('/api/prefs')),
        ('GET /api/groups', lambda: app.get('/api/groups')),
        ('GET /api/caps', lambda: app.get('/api/caps')),
        ('GET /api/alerts', lambda: app.get('/api/alerts')),
        ('GET /api/todo', lambda: app.get('/api/todo')),
        ('GET /api/later', lambda: app.get('/api/later')),
        ('GET /api/dispatch', lambda: app.get('/api/dispatch')),
        ('GET /api/browse', lambda: app.get('/api/browse')),
        ('GET /api/shared_files', lambda: app.get('/api/shared_files')),
        ('GET /api/project_notes', lambda: app.get('/api/project_notes', {'machine': ['studio'], 'sid': [sid]})),
        ('POST /api/route', lambda: app.post('/api/route', {'prompt': 'Check tests', 'rules': True})),
    ]
    for name in ('accounts', 'accounts/destinations', 'usage', 'budget', 'master', 'schedules', 'activity',
                 'cleanup', 'reaper', 'provider-icons', 'setup/options', 'push/devices', 'projects', 'library', 'chats'):
        probes.append(('GET /api/' + name, lambda name=name: app.get('/api/' + name)))
    for name in ('transcript/<id>/<sid>', 'asks/<id>/<sid>', 'places/<id>', 'folders/<id>', 'files/<id>'):
        path = '/api/' + name.replace('<id>', 'studio').replace('<sid>', sid)
        probes.append(('GET /api/' + name, lambda path=path: app.get(path)))
    for name in ('groups', 'chrome', 'tabs', 'prefs', 'schedules', 'master/estimate', 'alerts'):
        probes.append(('POST /api/' + name, lambda name=name: app.post('/api/' + name, EXAMPLES[name].copy())))
    out = {}
    for label, fn in probes:
        rep = fn()
        assert isinstance(rep, dict), f'{label} did not return a JSON object'
        out[label] = {k: _type_tag(v) for k, v in sorted(rep.items())}
    return out


SID = '11111111-2222-3333-4444-555555555555'
CHAT = dict(machine='studio', sid=SID)
GOAL = dict(goal='Check the preview', folder='example', machine='studio')
EXAMPLES = {
    'route': dict(prompt='Check tests', rules=True),
    'tabs': dict(device='work', tabs=['studio/' + SID], drafts=[]),
    'prefs': dict(show_all_chats=True),
    'alerts': CHAT,
    'schedules': dict(op='create', machine='studio', folder='example', prompt='Check the preview',
                      rule=dict(kind='daily', time='09:00', tz='local'), missed='skip'),
    'master/estimate': GOAL, 'master': dict(GOAL, request_id='example-start', base_branch='stage'),
    'master/<mid>/limits': dict(limits=dict(max_workers=3)),
    'master/<mid>/replace_master': dict(expected_job='0123456789ab', machine='studio'),
    'library/import': dict(machine='studio', kind='skill', source='example'),
    'groups': dict(op='create', name='Work'),
    'library/publish': dict(upload='example', offset=0, data=''),
    'library/new': dict(machine='studio', tool='example', brief='Check the preview'),
    'library/connect': dict(machine='studio', tool='example', on=True),
    'library/defaults': dict(tool='example', on=True),
    'library/rollback': dict(tool='example', version=1),
    'library/update': dict(tool='example', description='Check the preview'),
    'library/delete': dict(tool='example'),
    'library/attach': dict(CHAT, tools=['example']),
    'continue/preview': dict(CHAT, to='laptop', folder='example'),
    'relaunch': dict(CHAT, flags={}, when='idle'),
    'master/<mid>/pause': {}, 'master/<mid>/resume': {}, 'master/<mid>/stop': {},
    'master/<mid>/checks': dict(action='cleanup', worker='w-0123456789ab'),
    'master/tool': {'do': 'start', 'from': CHAT, 'task': 'Review the page', 'machine': 'studio'},
    'new': dict(machine='studio', folder='example', prompt='Check tests'),
    'message': dict(CHAT, text='Check tests', id='message-01', when='idle'),
    'answer': dict(CHAT, id='question-1', choice='deny'),
    'dispatch': {'from': CHAT, 'task': 'Check tests', 'machine': 'laptop', 'id': 'd-0123456789ab'},
    'action': dict(CHAT, verb='stop'), 'interrupt': CHAT, 'compact': CHAT, 'wake': CHAT,
    'handover': dict(CHAT, agent='codex', preview=True),
    'flags': dict(CHAT, want={}), 'usage/refresh': dict(account='default'),
    'chrome': dict(CHAT, chrome_machine='laptop'), 'privacy_settings': dict(machine='studio'),
    'push/devices': dict(remove='example'), 'push/test': {},
    'dispatch/<did>/stop': {'from': CHAT}, 'dispatch/<did>/pass_on': {'from': CHAT},
    'projects': dict(op='join', projects=['personal', 'work']),
    'later': dict(op='continue', **CHAT), 'keys/devices': dict(stay=True),
}


def shape(value):
    if isinstance(value, dict):
        return {k: shape(v) for k, v in value.items()}
    if isinstance(value, list):
        return [shape(value[0])] if value else []
    return _type_tag(value)


def operations(routes, responses):
    # Minimum success fields for variants not exercised by an in-process call.
    detail = dict(ok='bool', job=dict(id='str', state='str', workers=[dict(id='str', state='str')]))
    replies = {'GET /api/master/<mid>': detail,
               'GET /api/schedules/<sch>': dict(ok='bool', schedule='object'),
               'GET /api/transcript/<id>/<sid>': dict(ok='bool', items='list', start='int', end='int', more='bool'),
               'GET /api/stream': dict(v='int'),
               'POST /api/dispatch': dict(ok='bool', id='str', machine='str', label='str'),
               'POST /api/tabs': dict(ok='bool', tabs='list')}
    for path in ('master', 'master/<mid>/pause', 'master/<mid>/resume', 'master/<mid>/stop', 'master/<mid>/checks'):
        replies['POST /api/' + path] = detail
    replies.update({
        'GET /api/job/<id>/<job>': dict(ok='bool', state='str'),
        'GET /api/changes/<id>/<sid>': dict(ok='bool', sid='str', repo='bool'),
        'GET /api/changes/<id>/<sid>/file': dict(ok='bool', sid='str', path='str', patch='list',
                                                add='int', left='int', **{'del': 'int'}),
        'GET /api/library/sources': dict(ok='bool', skills='list', mcp='list'),
        'POST /api/library/defaults': dict(ok='bool', defaults='list'),
        'POST /api/library/update': dict(ok='bool', tool='str', auto='bool', when='str', description='str'),
        'GET /api/projects/status': dict(ok='bool', project='str', copies='list'),
        'GET /api/dispatch/<did>': dict(ok='bool', id='str', state='str'),
        'POST /api/continue/preview': dict(ok='bool', supported='bool', can_carry='bool'),
        'POST /api/master/tool': dict(ok='bool', worker=dict(id='str', state='str')),
        'POST /api/master/<mid>/replace_master': detail,
        'POST /api/master/<mid>/limits': detail,
        'POST /api/library/connect': dict(ok='bool', tool='str', machine='str', connected='bool'),
        'POST /api/library/attach': dict(ok='bool', machine='str', sid='str', tools='list'),
        'POST /api/library/delete': dict(ok='bool', tool='str'),
        'POST /api/library/rollback': dict(ok='bool', tool='str', latest='int'),
        'POST /api/library/publish': dict(ok='bool', have='int'),
        'POST /api/wake': dict(ok='bool', asleep='bool'),
    })
    for name in ('new', 'message', 'relaunch', 'library/new'):
        replies['POST /api/' + name] = dict(ok='bool', job='str', machine='str')
    replies.update(responses)
    replies['POST /api/usage/refresh'] = dict(responses['GET /api/usage'], asked='bool')
    keys = sorted(set(replies) | {'POST /api/' + name for name in EXAMPLES})
    ops = {}
    queries = {'changes/<id>/<sid>': dict(scope='str'),
               'changes/<id>/<sid>/file': dict(path='str', old='str', scope='str'),
               'library/sources': dict(machine='str'),
               'transcript/<id>/<sid>': dict(before='int', after='int', find='str', at='int'),
               'project_notes': dict(machine='str', sid='str'), 'projects/status': dict(project='str'),
               'files/<id>': dict(folder='str', name='str'), 'folders/<id>': dict(parent='str'),
               'sessions': dict(all='int', changes='int'), 'chats': dict(q='str', exclude='str'),
               'usage': dict(account='str'), 'budget': dict(account='str')}
    for key in keys:
        method, path = key.split()
        if path not in routes:
            raise ValueError('Contract without a route: ' + path)
        ops[key] = dict(version=1, body=shape(EXAMPLES[path[5:]]) if method == 'POST' else None,
                        response=replies.get(key), observed=key in responses)
        if method == 'GET' and path[5:] in queries:
            ops[key]['query'] = queries[path[5:]]
    return ops


# Shared wire fields verified across Rust (sb-core), Swift (ios/Shared/Core), and Kotlin (android-native/core).
CLIENT_CONTRACTS = {
    'rust': {
        'files': [
            'native/crates/sb-core/src/api.rs',
            'native/crates/sb-core/src/shared_files.rs',
            'native/crates/sb-core/src/project_notes.rs',
        ],
        'fields': [
            'machines', 'sessions', 'sid', 'folder', 'status', 'online', 'label',
            'files', 'path_shown', 'can_undo', 'project', 'agent_label',
            'keep_awake', 'awake_state',
        ],
    },
    'swift': {
        'files': [
            'ios/Shared/Core/Fleet.swift',
            'ios/Shared/Core/MachineSettings.swift',
        ],
        'fields': [
            'machines', 'sessions', 'sid', 'folder', 'status', 'online', 'label',
        ],
    },
    'kotlin': {
        'files': [
            'android-native/core/src/main/kotlin/dev/switchboard/core/Fleet.kt',
            'android-native/core/src/main/kotlin/dev/switchboard/core/NewSession.kt',
        ],
        'fields': [
            'machines', 'sessions', 'sid', 'folder', 'status', 'online', 'label',
        ],
    },
}


CLIENT_FIELD_TYPES = {
    'machines': 'list',
    'sessions': 'list',
    'files': 'list',
    'sid': 'str',
    'folder': 'str',
    'status': 'str',
    'online': 'bool',
    'label': 'str',
    'path_shown': 'str',
    'can_undo': 'bool',
    'project': 'str',
    'agent_label': 'str',
    'keep_awake': 'bool',
    'awake_state': 'dict',
}


def _typed_field_re(lang, field, kind):
    f = re.escape(field)
    if lang == 'rust':
        ty = {
            'list': r'(?:Option<\s*)?Vec<',
            'str': r'(?:Option<\s*)?String\b',
            'bool': r'(?:Option<\s*)?bool\b',
            'dict': r'(?:Option<\s*)?(?:Api[A-Z]\w*|serde_json::Value|BTreeMap<|HashMap<)',
        }[kind]
        return re.compile(r'\bpub\s+' + f + r'\s*:\s*' + ty)
    if lang == 'swift':
        ty = {
            'list': r'\[[^\]]+\]\??',
            'str': r'String\??',
            'bool': r'Bool\??',
            'dict': r'(?:[A-Z]\w*|\[String:\s*[^\]]+\])\??',
        }[kind]
        return re.compile(r'\b(?:var|let)\s+' + f + r'\s*:\s*' + ty)
    if lang == 'kotlin':
        ty = {
            'list': r'List<',
            'str': r'String\??',
            'bool': r'Boolean\??',
            'dict': r'(?:Map<|[A-Z]\w*\??)',
        }[kind]
        return re.compile(r'\b(?:val|var)\s+' + f + r'\s*:\s*' + ty)
    return re.compile(r'\b' + f + r'\b')


def check_client_types(contracts=None, root=None, skipped=None):
    """Verify every present client wire layer (Rust, Swift, Kotlin) declares the shared contract fields with matching
    types. Every contract field must declare an expected type in CLIENT_FIELD_TYPES (never silently falling back to
    an untyped name search)."""
    base = Path(root) if root is not None else ROOT
    specs = CLIENT_CONTRACTS if contracts is None else contracts
    errors = []
    for lang, spec in specs.items():
        tops = sorted({rel.split('/', 1)[0] for rel in spec['files'] if '/' in rel})
        if tops and all(not (base / t).exists() for t in tops):
            if skipped is not None:
                skipped[lang] = f'{", ".join(t + "/" for t in tops)} not present in this checkout'
            continue
        combined = ''
        for rel in spec['files']:
            p = base / rel
            if not p.is_file():
                errors.append(f'{lang}: missing file {rel}')
                continue
            combined += '\n' + p.read_text(encoding='utf-8')
        for field in spec['fields']:
            kind = CLIENT_FIELD_TYPES.get(field)
            if not kind:
                errors.append(f'{lang}: contract field {field!r} has no declared type in CLIENT_FIELD_TYPES')
            elif not _typed_field_re(lang, field, kind).search(combined):
                errors.append(f'{lang}: expected typed field {field!r} ({kind}) in {spec["files"]}')
        if contracts is None:
            for owner, fields in NESTED[lang].items():
                block = re.search(r'\b(?:struct|class)\s+' + owner + r'\b[^\n]*\n(.*?)(?=^[})])', combined, re.S | re.M)
                for field, kind in fields.items():
                    if kind.startswith('list:'):
                        name = kind.split(':')[1]
                        t = {'rust': 'Vec<' + name + '>', 'swift': '[' + name + ']', 'kotlin': 'List<' + name + '>'}[lang]
                        pattern = re.compile(r'\b' + field + r'\s*:\s*' + re.escape(t))
                    else:
                        pattern = _typed_field_re(lang, field, kind)
                    if not block or not pattern.search(block.group(1)):
                        errors.append(f'{lang}: expected {owner}.{field} ({kind})')
    return errors


NESTED = {
    lang: {root: {'machines': 'list:' + machine},
           machine: dict(sessions='list:' + session, online='bool', label='str'),
           session: dict(sid='str', status='str', folder='str')}
    for lang, root, machine, session in [('rust', 'ApiSessions', 'ApiMachine', 'ApiSession'),
                                         ('swift', 'Fleet', 'Machine', 'Session'), ('kotlin', 'Fleet', 'Machine', 'Session')]
}


def build_schema():
    routes, replies = extract_routes(), probe_live_replies()
    ops = operations(routes, replies)
    covered = {k.split()[1] for k, v in ops.items() if v['response'] is not None}
    return {
        'schema_version': 2,
        'operations': ops,
        'nested_clients': NESTED,
        'uncovered_paths': sorted(set(routes) - covered),
        'unverified_operations': [k for k, v in ops.items() if not v['observed']],
        'compatibility_rule': (
            'Additive only on existing routes: new fields must be optional with safe defaults; '
            'never rename, retype, or remove a field read by an older app without gating behind '
            'a capability flag in GET /api/sessions features[]. Run python3 scripts/api_spec.py --write '
            'when changing any route or top-level response field.'
        ),
        'routes': routes,
        'responses': replies,
        'client_contracts': CLIENT_CONTRACTS,
    }


def build_fixtures():
    """Made-up sample data covering every chat and computer state for UI design work."""
    now = 1791782400.0
    return {
        'note': 'Synthetic Switchboard API fixtures for UI design. Uses only Studio, Laptop, Personal, Work.',
        'now': now,
        'sessions_board': {
            'v': 42,
            'now': now,
            'origins': True,
            'features': ['sub_chats', 'shared_files', 'project_notes'],
            'machines': [
                {
                    'name': 'studio',
                    'label': 'Studio',
                    'os': 'mac',
                    'online': True,
                    'updated': now - 3,
                    'features': ['flags', 'places', 'codex', 'antigravity', 'shared_files', 'project_notes'],
                    'sessions': [
                        {'sid': '11111111-1111-1111-1111-111111111111', 'name': 'Fix payment retries', 'folder': 'checkout', 'project': 'checkout', 'agent': 'claude', 'account': 'work', 'status': 'waiting', 'state': 'waiting', 'alive': True, 'active': now - 180, 'ctx': 48000, 'model': 'claude-opus-4-6'},
                        {'sid': '22222222-2222-2222-2222-222222222222', 'name': 'Add dark mode tokens', 'folder': 'web-ui', 'project': 'web-ui', 'agent': 'codex', 'account': 'personal', 'status': 'busy', 'state': 'busy', 'alive': True, 'active': now - 12, 'ctx': 21000, 'model': 'gpt-5.4'},
                        {'sid': '33333333-3333-3333-3333-333333333333', 'name': 'Check API schema', 'folder': 'checkout', 'project': 'checkout', 'agent': 'antigravity', 'account': 'antigravity', 'status': 'idle', 'state': 'idle', 'alive': True, 'active': now - 90, 'cache_until': now + 210, 'ctx': 15000, 'model': 'gemini-3-pro'},
                        {'sid': '44444444-4444-4444-4444-444444444444', 'name': 'Refactor billing worker', 'folder': 'checkout', 'project': 'checkout', 'agent': 'claude', 'account': 'work', 'status': 'idle', 'state': 'idle', 'alive': True, 'active': now - 3600, 'ctx': 112000, 'model': 'claude-opus-4-6'},
                        {'sid': '55555555-5555-5555-5555-555555555555', 'name': 'Sub-chat: run lint', 'folder': 'checkout', 'project': 'checkout', 'agent': 'claude', 'account': 'work', 'status': 'busy', 'state': 'busy', 'alive': True, 'active': now - 5, 'parent': {'machine': 'studio', 'sid': '22222222-2222-2222-2222-222222222222'}},
                        {'sid': '66666666-6666-6666-6666-666666666666', 'name': 'Stalled build', 'folder': 'web-ui', 'project': 'web-ui', 'agent': 'claude', 'account': 'personal', 'status': 'busy', 'state': 'busy', 'stalled': True, 'alive': True, 'active': now - 900},
                        {'sid': '77777777-7777-7777-7777-777777777777', 'name': 'Held message chat', 'folder': 'web-ui', 'project': 'web-ui', 'agent': 'claude', 'account': 'personal', 'status': 'idle', 'state': 'idle', 'held': True, 'alive': True, 'active': now - 2400},
                        {'sid': '88888888-8888-8888-8888-888888888888', 'name': 'Finished migration', 'folder': 'checkout', 'project': 'checkout', 'agent': 'claude', 'account': 'work', 'status': 'stopped', 'state': 'stopped', 'alive': False, 'active': now - 7200},
                    ],
                },
                {
                    'name': 'laptop',
                    'label': 'Laptop',
                    'os': 'mac',
                    'online': False,
                    'updated': now - 4200,
                    'features': ['flags', 'places', 'shared_files', 'project_notes'],
                    'sessions': [],
                },
            ],
        },
        'shared_files': {
            'ok': True,
            'files': [
                {'id': 'claude:CLAUDE.md', 'path_shown': '~/.claude/CLAUDE.md', 'mode': 'shared', 'status': 'different', 'can_undo': True},
                {'id': 'codex:AGENTS.md', 'path_shown': '~/.codex/AGENTS.md', 'mode': 'only_here', 'status': 'same', 'can_undo': False},
                {'id': 'claude:rules/api.md', 'path_shown': '~/.claude/rules/api.md', 'mode': 'only_here', 'status': 'refused', 'can_undo': False},
            ],
        },
        'project_notes': {
            'ok': True,
            'project': 'checkout',
            'notes': [
                {'machine': 'laptop', 'label': 'Laptop', 'agent': 'claude', 'agent_label': 'Claude Code', 'name': 'MEMORY.md', 'title': 'Checkout notes', 'text': 'Always run unit tests with temp HOME.\n'},
            ],
            'offline': [],
            'unsupported': [],
        },
        'requests': EXAMPLES,
        'jobs': [{'state': state, 'id': 'm-0123456789ab', 'workers': [{'id': 'w-0123456789ab', 'state': worker}]}
                 for state, worker in [('running', 'working'), ('paused', 'asked'), ('running', 'conflict'), ('stopped', 'merged')]],
        'delivery': [{'state': state} for state in ('waiting', 'starting', 'started', 'unclear', 'failed', 'cancelled')],
        'transcript': dict(ok=True, sid=SID, start=5, end=12, size=12, more=True, items=[dict(k='text', text='Ready', o=5)]),
        'errors': {
            'forbidden_non_person': {'ok': False, 'error': 'Only a person can change this, in the Switchboard app.'},
            'trust_needed': {'ok': False, 'need': 'trust', 'folder_shown': '~/Projects/checkout', 'error': 'Allow Claude to work in ~/Projects/checkout first.'},
            'offline': {'ok': False, 'error': 'Laptop is offline.'},
        },
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--write', action='store_true', help='Write docs/api/schema.json and docs/api/fixtures.json')
    ap.add_argument('--check', action='store_true', help='Check code and clients against docs/api/schema.json')
    args = ap.parse_args()
    schema = build_schema()
    print('Paths without a reply:', ', '.join(schema['uncovered_paths']))
    print('Operations without a live probe:', ', '.join(schema['unverified_operations']))
    fixtures = build_fixtures()
    if args.write:
        SCHEMA_PATH.parent.mkdir(parents=True, exist_ok=True)
        SCHEMA_PATH.write_text(json.dumps(schema, indent=2, sort_keys=False) + '\n', encoding='utf-8')
        FIXTURES_PATH.write_text(json.dumps(fixtures, indent=2, sort_keys=False) + '\n', encoding='utf-8')
        print(f'Wrote {len(schema["routes"])} routes and {len(schema["responses"])} response schemas to {SCHEMA_PATH}')
        return 0
    # Default: --check
    saved = json.loads(SCHEMA_PATH.read_text(encoding='utf-8'))
    if saved.get('routes') != schema['routes']:
        added = sorted(set(schema['routes']) - set(saved.get('routes', {})))
        removed = sorted(set(saved.get('routes', {})) - set(schema['routes']))
        print(f'API route drift! added={added} removed={removed}', file=sys.stderr)
        return 1
    if saved != schema:
        print('API response field drift! Run python3 scripts/api_spec.py --write', file=sys.stderr)
        return 1
    if json.loads(FIXTURES_PATH.read_text(encoding='utf-8')) != fixtures:
        print('API fixtures changed. Run python3 scripts/api_spec.py --write', file=sys.stderr)
        return 1
    errs = check_client_types()
    if errs:
        print('Client type drift:\n' + '\n'.join(errs), file=sys.stderr)
        return 1
    print(f'API contract OK ({len(schema["routes"])} routes, {len(schema["responses"])} live response checks, Rust/Swift/Kotlin verified)')
    return 0


if __name__ == '__main__':
    sys.exit(main())
