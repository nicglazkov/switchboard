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


def probe_live_replies(http=None):
    """Run an in-process server.App with stand-ins and capture real top-level field schemas."""
    from unittest.mock import patch
    import socket
    with tempfile.TemporaryDirectory(prefix='sb-apispec-') as tmp:
        with patch.dict(os.environ, HOME=tmp, USERPROFILE=tmp, SWITCHBOARD_HUB_URL='http://127.0.0.1:1',
                        SWITCHBOARD_NODE_CONTROL='http://127.0.0.1:1',
                        SWITCHBOARD_CONFIG_DIR=str(Path(tmp) / 'cfg'),
                        SWITCHBOARD_STATE_DIR=str(Path(tmp) / 'state'),
                        SWITCHBOARD_NODE_CONFIG=str(Path(tmp) / 'cfg' / 'node.json')):
            with patch.object(socket.socket, 'connect', side_effect=OSError('Offline API probe')), patch.object(sys, 'path', sys.path.copy()):
                return _probe(Path(tmp), http)


def _probe(tmp, http=None):
    from unittest.mock import patch
    from email.message import Message
    from io import BytesIO
    from types import SimpleNamespace
    import base64, hashlib, tarfile
    sys.path.insert(0, str(SERVER_DIR))
    import fleet, server  # noqa: E402

    mach = [
        {'name': 'studio', 'label': 'Studio', 'target': 'me@studio'},
        {'name': 'laptop', 'label': 'Laptop', 'target': 'me@laptop', 'remote_run': True},
    ]
    sid = '11111111-2222-3333-4444-555555555555'

    pack = BytesIO()
    with tarfile.open(fileobj=pack, mode='w:gz') as archive:
        for path, data in [('.claude-plugin/plugin.json', b'{"name":"example"}'), ('skills/example/SKILL.md', b'Example')]:
            info = tarfile.TarInfo(path)
            info.size = len(data)
            archive.addfile(info, BytesIO(data))
    bundle = pack.getvalue()
    copies = {'studio': 'New notes', 'laptop': None}
    children = []

    def rpc(target, req, timeout):
        name = 'studio' if 'studio' in target else 'laptop'
        v = req['verb']
        if v == 'project_prep_names':
            return {'ok': True, 'missing_keys': ['EXAMPLE_KEY']}
        if v == 'list':
            sessions = [{
                'sid': sid, 'name': 'Fix parser', 'folder': 'switchboard', 'project': 'switchboard',
                'status': 'idle', 'state': 'idle', 'alive': True, 'agent': 'claude', 'account': 'default',
                'kind': 'background', 'bg_id': 'b'*12, 'title': 'Fix parser', 'mtime': 1700000000.0, 'active': 1700000000.0, 'ctx': 12000, 'model': 'claude-opus-4-6',
            }] + children if name == 'studio' else []
            return {'ok': True, 'sessions': sessions, 'os': 'mac', 'features': ['flags', 'places', 'shared_files', 'project_notes', 'transcript', 'answer', 'files', 'compact', 'upload', 'handover', 'relaunch', 'busy', 'subagents', 'root_dirs', 'mcp', 'search', 'caps', 'prep', 'prep_names', 'changes', 'pr', 'remote_run', 'chat_evidence', 'library']}
        if v == 'transcript':
            return build_fixtures()['transcript']
        if v == 'library_pack':
            return dict(ok=True, size=len(bundle), sha256=hashlib.sha256(bundle).hexdigest(), id='example')
        if v == 'library_chunk':
            return dict(ok=True, data=base64.b64encode(bundle[req['offset']:][:req['size']]).decode())
        if v == 'cmd_run':
            return dict(ok=True, run_id=req['run_id'], state='running', done=False)
        if v == 'cmd_poll':
            return dict(ok=True, run_id=req['run_id'], state='running', snap_id=None, keep_work=True, done=False,
                        exit_code=None, offset=0, next_offset=0, truncated=False, output='')
        if v == 'cmd_fetch_file':
            return dict(ok=True, run_id=req['run_id'], path=req['path'], size=2,
                        sha256=hashlib.sha256(b'Hi').hexdigest(), b64='SGk=')
        if v == 'cmd_stop':
            return dict(ok=True, run_id=req['run_id'], snap_id=None, state='stopped', done=True, keep_work=False)
        if v == 'chat_evidence':
            return dict(ok=True, previews=[])
        if v == 'upload':
            return dict(ok=True, path='uploads/example.txt', name=req['name'])
        if v == 'thread_pieces':
            return dict(ok=True, pieces=[dict(sid=x, tokens=100) for x in req['sids']])
        if v == 'thread_cost':
            return dict(ok=True, tokens=req['tokens'])
        if v == 'summary':
            return dict(ok=True, sid=sid, title='Fix parser', first={}, recent=[], answer='', cwd='example',
                        model='opus', ctx=12000, size=500, last=1700000000.0)
        if v == 'subagents':
            return dict(ok=True, sid=sid, agents=[], counts={}, more=0, now=1700000000.0)
        if v == 'mcp':
            return dict(ok=True, servers=[], root='Work', agents=[], styles=[])
        if v == 'root_dirs':
            return dict(ok=True, path='', shown='Work', folders=[], current='Work', set=True, suggest='~')
        if v == 'folder_check':
            return dict(ok=True, folder='example', shown='example', trust='yes')
        if v == 'busy':
            return dict(ok=True, live=False, commands=[], subagents=[], pending=[], replying=False, summary='')
        if v == 'handoff_text':
            return dict(ok=True, text='Check the example.')
        if v == 'interrupt':
            return dict(ok=True, how='prompt')
        if v == 'setup_fix':
            return dict(ok=True, fixed=['example'])
        if v == 'voice_plan':
            return dict(ok=True, sdp='v=0')
        if v == 'privacy_settings':
            return dict(ok=True, opened=True)
        if v == 'pr_open':
            return dict(ok=True, sid=sid, checkout='example', folders=[], branch='work', opened=True,
                        existed=False, pr=dict(state='open'))
        if v == 'pr':
            return dict(ok=True, repo=True, branch='example', pr=None)
        if v == 'changes':
            return dict(ok=True, sid=sid, repo=False)
        if v == 'search':
            return dict(ok=True, hits=[], more=False)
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
            text = copies[name]
            if text is None:
                return dict(ok=True, files=[dict(id='claude:CLAUDE.md', exists=False)])
            return dict(ok=True, files=[dict(id='claude:CLAUDE.md', exists=True, text=text, size=len(text),
                                             sha256=hashlib.sha256(text.encode()).hexdigest(), mtime=1700000000.0)])
        if v == 'sync_file_write':
            copies[name] = req['text']
            return dict(ok=True, id=req['id'], backup_id='example')
        if v == 'sync_file_undo':
            copies[name] = None
            return dict(ok=True, id=req['id'], restored=True)
        if v == 'project_notes':
            return {'ok': True, 'project': req.get('project', ''), 'notes': [dict(agent='claude', name='MEMORY.md',
                        text='Notes from ' + name, mtime=1700000000.0)]}
        return {'ok': True}

    state_dir, cfg_dir = tmp / 'state', tmp / 'cfg'
    state_dir.mkdir()
    cfg_dir.mkdir()
    (cfg_dir / 'caps.json').write_text(json.dumps({'studio': True, 'laptop': True}), encoding='utf-8')
    app = server.App(fleet.Fleet(mach, rpc), state_dir=state_dir, web_dir=state_dir, sleep=lambda s: None,
                     clock=lambda: 1700000010.0, poll_every=0, retry_waits=(0, 0), cfg_dir=cfg_dir)
    app.fleet.poll()
    app.feat.auto.refresh(app.fleet.snapshot()['machines'], wait=2)

    # Exercise request validation and durable job submission, leaving the actual worker idle.
    app._drive = lambda jid: None
    app._poll_soon = app._refresh_soon = app.alerts.soon = lambda *a, **kw: None
    app._look_for_builds = lambda: dict(ok=True, latest={}, base='', set_up=True, feed={}, page='', source='page')
    app.feat.threads.observe(app.fleet.snapshot()['machines'])
    app._live = lambda jid: None
    app._refresh_queue = lambda: None
    desktop = 'SwitchboardDesktop'
    def control(method, path, *args, **kwargs):
        if path == '/pair/new':
            return dict(code='example', link='example', expires=1700000600)
        if path == '/connection':
            return dict(ok=True, method='same_network', active=True, available=True)
        if path == '/devices':
            return dict(ok=True, devices=[])
        return dict(ok=True, machine='studio')

    def file_request(upload=False):
        handler = server.make_handler(app)
        req = object.__new__(handler)
        req._guarded = lambda action: action()
        if not upload:
            req.path = '/api/file-check?machine=studio&size=2'
            return req.do_GET()
        data = json.dumps(EXAMPLES['upload']).encode()
        req.path = '/api/upload'
        req.rfile = BytesIO(data)
        req.headers = Message()
        req.headers['Content-Length'] = str(len(data))
        req.headers['Content-Type'] = 'application/json'
        req.headers['X-Switchboard'] = '1'
        return req.do_POST()

    def share():
        preview = app.post('/api/shared_files/diff', EXAMPLES['shared_files/diff'], ua=desktop)
        expected = {r['machine']: r['target_sha256'] for r in preview['diffs']}
        result = app.post('/api/shared_files/apply', dict(EXAMPLES['shared_files/apply'],
                          source_sha256=preview['source_sha256'], expected=expected), ua=desktop)
        assert result['written'] == ['laptop']
        return result

    def compact():
        prior = 'aaaaaaaa-2222-3333-4444-555555555555'
        app.feat.threads.observe([dict(name='studio', sessions=[dict(sid=prior, active=1700000000.0)])])
        app.feat.threads.link('studio/' + sid, 'studio/' + prior)
        return app.post('/api/compact', CHAT)

    def cancel():
        job = app._submit('stop', 'laptop', dict(req=dict(verb='stop', sid=sid), wait_idle=True), 'Stop')['job']
        app._set(job, step='waiting')
        return app.post('/api/job/cancel', dict(job=job))

    def setup_fix():
        with patch.object(app.fleet, 'poll_one', return_value=None):
            return app.post('/api/setup_fix', EXAMPLES['setup_fix'])

    def choose_note():
        review = app.get('/api/project_notes', dict(machine=['studio'], sid=[sid], compare=['1']))
        note, = review['notes']
        other, = note['conflicts']
        return app.post('/api/shared_files/note', dict(EXAMPLES['shared_files/note'], revision=review['revision'],
                        note_id=note['note_id'], other_id=other['note_id']), ua=desktop)

    def queued():
        item = app.feat.later.add('start', 'studio', dict(req=EXAMPLES['new']), 'Example',
                                  dict(kind='at', at=app.clock() + 3600))
        return app.get('/api/later/' + item['later'])

    def reminder():
        app.post('/api/todo/agent', {'from': CHAT, 'do': 'add', 'text': 'Look at the pictures'})
        item = app.get('/api/todo')['chats'][0]['items'][0]
        return app.post('/api/todo/private', dict(EXAMPLES['todo/private'], id=item['id']), ua=desktop)

    def tell_parent():
        dispatch = app.feat.dispatch
        child = EXAMPLES['subchats/tell_parent']['from']
        with dispatch.lock:
            rec = dispatch.d[EXAMPLES['subchats']['id']]
            rec.update(state='done', sid=child['sid'], machine=child['machine'], over=app.clock())
        children.append(dict(child, kind='background', agent='claude', status='idle', title='Review',
                             active=app.clock(), bg_id='c'*12))
        app.fleet.poll()
        app.feat.threads.observe(app.fleet.snapshot()['machines'])
        with patch.object(app.feat.subs, '_schedule_up'):
            return app.post('/api/subchats/tell_parent', EXAMPLES['subchats/tell_parent'])

    def pass_on():
        dispatch = app.feat.dispatch
        with dispatch.lock:
            dispatch._ask(dispatch.d['d-0123456789ab'], app.clock(), 'question', 'Which example?', 0)
        return app.post('/api/dispatch/d-0123456789ab/pass_on', EXAMPLES['dispatch/<did>/pass_on'])

    def trace():
        with patch.object(app.trace, 'on', return_value=True):  # its owner turns it on; without that it answers 404
            return app.post('/api/trace', EXAMPLES['trace'], ua=desktop)

    def login():
        with patch.multiple(server.serverctl, mode=lambda: 'windows', stuck=lambda: False), \
                patch.object(server.serverctl.winhome, 'login', return_value=True):
            return app.post('/api/server/login', EXAMPLES['server/login'], ua=desktop)

    def push():
        sender = SimpleNamespace(sandbox=False, push=lambda *a, **kw: (200, ''))
        with patch.object(app, 'push_test', server.Pushers(sender, app).test):
            return app.post('/api/push/test', {})

    def mode():
        cfg = SimpleNamespace(keys='off', path=cfg_dir / 'server.json')
        with patch.object(app, 'server_cfg', cfg):
            return app.post('/api/keys/mode', EXAMPLES['keys/mode'])

    def management(name):
        # Only exercise the handoff to a process launcher. No child can run.
        ctl = server.serverctl
        (tmp / 'switchboard').touch()
        with patch.multiple(ctl, BIN=tmp, mode=lambda: 'systemd', version=lambda: ('1.0.0', 'example'),
                            update_keys=lambda: ['example'], hub_installed=lambda: True), \
                patch.object(ctl.releases_mod, 'repo', return_value='example/example'), \
                patch.object(ctl.winhome, 'installed', return_value=tmp), \
                patch.object(ctl.winhome, 'login', return_value=True), \
                patch.object(ctl.winhome, 'shell', return_value=['example']), \
                patch.object(ctl, 'detach') as launch, patch('subprocess.Popen', side_effect=AssertionError):
            result = app.post('/api/' + name, EXAMPLES[name], ua=desktop)
            launch.assert_called_once()
            return result

    def special_replies():
        # One binary route and one retired action have no successful JSON object.
        handler = server.make_handler(app)
        req = object.__new__(handler)
        req._refused = lambda: False
        sent = []
        req._send = lambda code, body, *args, **kw: sent.append((code, body, args))
        icons = state_dir / 'provider-icons'
        icons.mkdir(exist_ok=True)
        data = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=')
        (icons / 'example.png').write_bytes(data)
        req.path = '/api/provider-icon?name=example'
        req.do_GET()
        status, body, args = sent.pop()
        if status != 200 or body != data or args[0] != 'image/png':
            raise ValueError('Expected a PNG icon')
        icon = dict(status=status, content_type=args[0], body='bytes')
        with patch.dict(app.feat.master.jobs, {'m-0123456789ab': {}}):
            req._guarded(lambda: app.post('/api/master/m-0123456789ab/answer', {}, ua=desktop))
        status, body, _ = sent.pop()
        if status != 409 or body.get('ok') is not False:
            raise ValueError('Expected a referral to the worker chat')
        return {'GET /api/provider-icon': icon,
                'POST /api/master/<mid>/answer': dict(status=status, content_type='application/json', body=shape(body))}

    def server_info():
        with patch.multiple(server.serverctl, mode=lambda: 'checkout', version=lambda: ('1.0', 'example'),
                            version_note=lambda: '', hub=lambda: {}, downloads=lambda keys: {}):
            return app.get('/api/server')

    probes = [
        ('GET /api/server', server_info),
        ('POST /api/server/login', login),
        ('GET /api/server/logs', lambda: app.get('/api/server/logs')),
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
        ('GET /api/project_notes', lambda: app.get('/api/project_notes', {'machine': ['studio'], 'sid': [sid], 'compare': ['1']})),
        ('POST /api/route', lambda: app.post('/api/route', {'prompt': 'Check tests', 'rules': True})),
    ]
    for name in ('accounts', 'accounts/destinations', 'usage', 'budget', 'master', 'schedules', 'activity',
                 'cleanup', 'reaper', 'provider-icons', 'setup/options', 'push/devices', 'projects', 'library', 'chats',
                 'app', 'updates', 'connections', 'keys/readiness', 'keys/devices', 'failover', 'search/index'):
        probes.append(('GET /api/' + name, lambda name=name: app.get('/api/' + name)))
    for name, query in [('library/sources', dict(machine='studio')), ('search', dict(q='parser')), ('flags', CHAT), ('limit-switch', CHAT), ('prep', dict(machine='studio', folder='example')),
                        ('folder_check/<id>', dict(folder='example'))]:
        path = '/api/' + name.replace('<id>', 'studio')
        q = {k: [v] for k, v in query.items()}
        probes.append(('GET /api/' + name, lambda path=path, q=q: app.get(path, q)))
    for name in ('pr/<id>/<sid>', 'changes/<id>/<sid>', 'thread/<id>/<sid>', 'summary/<id>/<sid>', 'handoff/<id>/<sid>', 'subagents/<id>/<sid>',
                 'todo/<id>/<sid>', 'machines/<id>/caps', 'machines/<id>/folders', 'machines/<id>/mcp',
                 'transcript/<id>/<sid>', 'asks/<id>/<sid>', 'places/<id>', 'folders/<id>', 'files/<id>'):
        path = '/api/' + name.replace('<id>', 'studio').replace('<sid>', sid)
        probes.append(('GET /api/' + name, lambda path=path: app.get(path)))
    for name in ('groups', 'chrome', 'tabs', 'prefs', 'schedules', 'master/estimate', 'alerts', 'prep',
                 'pr', 'subchats/decline/clear', 'flags', 'answer', 'interrupt', 'privacy_settings', 'voice', 'shared_files/mode', 'shared_files/diff',
                 'pair', 'pair_device', 'term', 'model_switch', 'chat-evidence', 'refresh', 'setup/options/answer', 'voice_mode', 'updates/later', 'todo/agent', 'todo/send', 'event', 'continue', 'handover',
                 'usage/refresh', 'widget-token', 'devices', 'new', 'start-receipt', 'subchats', 'message', 'message_receipt', 'remote_run', 'dispatch',
                 'library/import', 'library/defaults', 'library/attach', 'library/update', 'library/rollback', 'library/delete'):
        probes.append(('POST /api/' + name, lambda name=name: app.post('/api/' + name, EXAMPLES[name].copy(), ua='SwitchboardDesktop')))
    probes.extend([
        ('POST /api/trace', trace),
        ('GET /api/remote_run/<run>', lambda: app.get('/api/remote_run/r-0123456789ab')),
        ('GET /api/remote_run/<run>/file', lambda: app.get('/api/remote_run/r-0123456789ab/file', dict(path=['example.txt']))),
        ('POST /api/remote_run/<run>/stop', lambda: app.post('/api/remote_run/r-0123456789ab/stop', {})),
        ('GET /api/file-check', file_request),
        ('POST /api/upload', lambda: file_request(True)),
        ('POST /api/compact', compact),
        ('POST /api/job/cancel', cancel),
        ('POST /api/voice_plan', lambda: app.post('/api/voice_plan', EXAMPLES['voice_plan'], ua='SwitchboardApp')),
        ('GET /api/dispatch/<did>', lambda: app.get('/api/dispatch/d-0123456789ab')),
        ('POST /api/dispatch/<did>/pass_on', pass_on),
        ('POST /api/dispatch/<did>/stop', lambda: app.post('/api/dispatch/d-0123456789ab/stop', EXAMPLES['dispatch/<did>/stop'])),
        ('POST /api/shared_files/note', choose_note),
        ('POST /api/shared_files/apply', share),
        ('POST /api/shared_files/undo', lambda: app.post('/api/shared_files/undo', EXAMPLES['shared_files/undo'], ua=desktop)),
        ('GET /api/later/<qid>', queued),
        ('GET /api/schedules/<sch>', lambda: app.get('/api/schedules/' + app.feat.later.schedules.items[0]['id'])),
        ('GET /api/job/<id>/<job>', lambda: app.get('/api/job/server/' + next(iter(app.jobs)))),
        ('POST /api/setup_fix', setup_fix),
        ('POST /api/keys/mode', mode),
        ('POST /api/push/test', push),
        ('POST /api/server/restart', lambda: management('server/restart')),
        ('POST /api/server/update', lambda: management('server/update')),
        ('POST /api/subchats/tell_parent', tell_parent),
        ('POST /api/subchats/<did>/tell', lambda: app.post('/api/subchats/d-123456789abc/tell', EXAMPLES['subchats/<did>/tell'])),
        ('POST /api/action', lambda: app.post('/api/action', EXAMPLES['action'], ua=desktop)),
        ('POST /api/todo/private', reminder),
        ('POST /api/live', lambda: app.post('/api/live', dict(EXAMPLES['live'], job=next(iter(app.jobs))))),
    ])
    with patch.object(server.nodes_mod, 'control_call', control), \
            patch.object(server.nodes_mod, 'hub_call', return_value=dict(code='example', expires=1700000600)), \
            patch.object(server.nodes_mod, 'downloads_base', return_value=None), \
            patch.object(server.serverctl, 'logs', return_value=''):
        out = collect(probes)
        if http is not None:
            http.update(special_replies())
        return out


def collect(probes):
    out = {}
    for label, fn in probes:
        try:
            rep = fn()
        except Exception as exc:
            raise RuntimeError(f'API probe failed for {label}: {exc}') from exc
        implicit = label in {'GET /api/sessions', 'GET /api/summary', 'GET /api/caps',
                             'GET /api/provider-icons', 'POST /api/refresh'}
        if not isinstance(rep, dict) or not rep or rep.get('ok', implicit) is not True or rep.get('need'):
            raise ValueError(f'{label} did not return a successful JSON object')
        if label in ('POST /api/new', 'POST /api/message', 'POST /api/dispatch', 'POST /api/subchats'):
            if not isinstance(rep.get('job'), str) or not rep['job'].strip():
                raise ValueError(f'{label} returned no job ticket')
        out[label] = {k: _type_tag(v) for k, v in sorted(rep.items())}
    return out


SID = '11111111-2222-3333-4444-555555555555'
CHAT = dict(machine='studio', sid=SID)
GOAL = dict(goal='Check the preview', folder='example', machine='studio')
EXAMPLES = {
    'route': dict(prompt='Check tests', rules=True),
    'pr': dict(CHAT, title='Example', github='example/repo', branch='work', base='main',
               head='a'*40, account='example', **{'from': 'example/repo'}),
    'subchats/decline/clear': dict(CHAT, id='example'),
    'server/restart': {}, 'server/update': dict(version='1.0.1', sha256='b'*64),
    'keys/mode': dict(keys='off'), 'server/login': dict(on=True),
    'pair': {}, 'pair_device': {}, 'setup_fix': dict(machine='studio', fix='mcp-path'),
    'term': CHAT, 'model_switch': dict(CHAT, op='dismiss'), 'chat-evidence': dict(CHAT, op='previews'),
    'remote_run': dict(to='laptop', folder='example', command='echo example', run_id='r-0123456789ab'),
    'remote_run/<run>/stop': {},
    'subchats/tell_parent': {'from': dict(machine='studio', sid='bbbbbbbb-2222-3333-4444-555555555555'),
                              'text': 'Review complete.'},
    'subchats/<did>/tell': {'from': CHAT, 'text': 'Please check the example again.'},
    'subchats': {'from': CHAT, 'task': 'Review the example.', 'id': 'd-123456789abc'},
    'setup/options/answer': dict(answer='keep'),
    'voice_plan': dict(CHAT, op='start', sdp='v=0', session='a'*32, confirmed=True),
    'voice_mode': dict(CHAT, op='off', id='a'*32),
    'upload': dict(machine='studio', name='example.txt', data='SGk='),
    'job/cancel': dict(job='example'),
    'prep': dict(op='hint', machine='studio', folder='example'),
    'shared_files/apply': dict(id='claude:CLAUDE.md', source='studio', targets=['laptop'],
                               source_sha256='a'*64, expected=dict(laptop=None)),
    'shared_files/undo': dict(id='claude:CLAUDE.md'),
    'event': dict(event='ping', machine='studio', session_id=SID, why='stop'),
    'todo/private': dict(CHAT, id='example', do='done'), 'todo/send': CHAT, 'todo/agent': {'from': CHAT, 'do': 'list'},
    'updates/later': dict(id='server', target='1.0'),
    'continue': dict(CHAT, to='laptop', folder='example', preview=True),
    'refresh': {}, 'live': dict(job='example', token='d'*64),
    'shared_files/note': dict(CHAT, action='choose', note_id='a'*64, other_id='b'*64, revision='0'),
    'voice': dict(session='example-session-01', text='What needs me?'),
    'shared_files/mode': dict(id='claude:CLAUDE.md', mode='shared', source='studio'),
    'shared_files/diff': dict(id='claude:CLAUDE.md', source='studio', targets=['laptop']),
    'widget-token': dict(token='a' * 64, name='Example'),
    'devices': dict(token='b' * 64, name='Example'),
    'tabs': dict(device='work', tabs=['studio/' + SID], drafts=[]),
    'prefs': dict(show_all_chats=True),
    'alerts': CHAT,
    'schedules': dict(op='create', machine='studio', folder='example', prompt='Check the preview',
                      rule=dict(kind='daily', time='09:00', tz='local'), missed='skip'),
    'master/estimate': GOAL, 'master': dict(GOAL, request_id='example-start', base_branch='stage', review_plan=True, combined_pr=False),
    'master/<mid>/limits': dict(limits=dict(max_workers=3)),
    'master/<mid>/replace_master': dict(expected_job='0123456789ab', machine='studio'),
    'library/import': dict(machine='studio', kind='skill', source='example'),
    'groups': dict(op='create', name='Work'),
    'library/publish': dict(upload='f'*32, offset=0, data=''),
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
    'start-receipt': dict(id='b'*32, start=dict(machine='studio', folder='example', prompt='Check tests')),
    'message': dict(CHAT, text='Check tests', id='message-01', when='idle'),
    'message_receipt': dict(CHAT, id='message-01'),
    'trace': dict(now=1700000000.5, lines=[dict(at=1700000000.0, id='0123456789abcdef', step='tap', what='send')]),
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
    keys = sorted(set(replies) | {'POST /api/' + name for name in EXAMPLES})
    ops = {}
    queries = {'remote_run/<run>': dict(offset='int', wait_s='float'), 'remote_run/<run>/file': dict(path='str'),
               'file-check': dict(machine='str', size='int'), 'limit-switch': dict(machine='str', sid='str'), 'flags': dict(machine='str', sid='str'), 'search': dict(q='str'), 'prep': dict(machine='str', folder='str'),
               'folder_check/<id>': dict(folder='str'), 'machines/<id>/folders': dict(path='str'),
               'changes/<id>/<sid>': dict(scope='str'),
               'changes/<id>/<sid>/file': dict(path='str', old='str', scope='str'),
               'library/sources': dict(machine='str'),
               'transcript/<id>/<sid>': dict(before='int', after='int', find='str', at='int'),
               'project_notes': dict(machine='str', sid='str', compare='int', include_local='int'), 'projects/status': dict(project='str'),
               'files/<id>': dict(folder='str', name='str'), 'folders/<id>': dict(parent='str'),
               'sessions': dict(all='int', changes='int'), 'chats': dict(q='str', exclude='str'),
               'usage': dict(account='str'), 'budget': dict(account='str')}
    job_fields = {'job.plan_pending': 'bool', 'job.combined_pr': 'bool', 'job.plan_token': 'str',
                  'job.job_pr': 'str', 'job.workers[].agent_reason': 'str'}
    optional = {
        'POST /api/start-receipt': dict(machine='str', job='str'),
        'POST /api/message_receipt': dict(machine='str', job='str'),
        'GET /api/master/<mid>': job_fields,
        'GET /api/project_notes': {'notes[].conflicts': [dict(note_id='str', text='str', label='str', saved='bool')]},
        'GET /api/schedules': {'schedules[].hold_reason': 'str'},
        'GET /api/schedules/<sch>': {'schedule.hold_reason': 'str'},
        'POST /api/master/<mid>/checks': {**job_fields, 'job.merge_queue[].copies': 'str'},
    }
    for key in keys:
        method, path = key.split()
        if path not in routes:
            raise ValueError('Contract without a route: ' + path)
        ops[key] = dict(version=1, body=shape(EXAMPLES[path[5:]]) if method == 'POST' else None,
                        response=replies.get(key), observed=key in responses)
        if key == 'POST /api/model_switch':
            ops[key]['optional_body_fields'] = {'revision': 'str'}
        if key == 'GET /api/sessions':
            ops[key].setdefault('optional_response_fields', {})['machines[].sessions[].model_switch.revision'] = 'str'
        if key in optional:
            ops[key]['optional_response_fields'] = optional[key]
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
    http = {}
    routes, replies = extract_routes(), probe_live_replies(http)
    ops = operations(routes, replies)
    for key, response in http.items():
        ops[key] = dict(version=1, body=None, observed=True, response=response)
    ops['GET /api/provider-icon']['query'] = dict(name='str')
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
