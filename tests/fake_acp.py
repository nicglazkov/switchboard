"""A stand-in for an agent that speaks ACP (Antigravity CLI and others): `fake_acp.py acp`, one JSON-RPC message a line, as
agentclientprotocol.com describes version 1. It needs no account and reaches nothing. What a message to it says decides
what it does (see `turn`). FAKE_ACP_DIR holds its chats, so that another start can open them again, and `got.txt`, every
line it was sent. FAKE_ACP_VERSION is what --version says: below 1.5.0 it knows no `acp`. FAKE_ACP_BE changes the start (`files`: a message can
have files in it).
`login`, `login --status` and `logout` go by the file signed_in there; cli.txt is every such call, and `models`. With
AGY_CLI_FORCE_FILE_TOKEN_STORAGE it is the file in_file instead, and a file named locked makes every chat need the right one.
Each chat keeps its model as agy does (<chat>.model). A model named in the file gone is offered no more. The chat named in the file shut opens no more."""
import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

DIR, BE = Path(os.environ['FAKE_ACP_DIR']), os.environ.get('FAKE_ACP_BE', '')
VERSION = os.environ.get('FAKE_ACP_VERSION', '1.5.30')
IN_FILE = os.environ.get('AGY_CLI_FORCE_FILE_TOKEN_STORAGE') == 'true'
MODELS = [('gemini-4-neon-high', 'Gemini Neon (High)'), ('gemini-4-neon-low', 'Gemini Neon (Low)'), ('gemini-helium-low', 'Gemini Helium (Low)'),
          ('gemini-helium-medium', 'Gemini Helium (Medium)'), ('gemini-pro-orchestrator', 'Orchestrator (Carbon)')]
# how it was asked: about its file, and whether it could reach the session's bus, and so a keyring that asks for its password
MODE = (' (file)' if IN_FILE else '') + (' (no bus)' if '/nonexistent' in os.environ.get('DBUS_SESSION_BUS_ADDRESS', '')
                                        and not {'DISPLAY', 'WAYLAND_DISPLAY', 'XDG_RUNTIME_DIR', 'GNOME_KEYRING_CONTROL'} & set(os.environ) else '')
lock = threading.Lock()
answers, stopped, ready, active = {}, {}, False, set()


def send(**msg):
    with lock:
        sys.stdout.write(json.dumps(dict(msg, jsonrpc='2.0')) + '\n')
        sys.stdout.flush()


def update(sid, kind, /, **kw):
    p = {'sessionId': sid, 'update': dict(kw, sessionUpdate=kind)}
    send(method='session/update', params=dict(reversed(p.items())) if BE == 'id last' else p)


def say(sid, text, kind='agent_message_chunk'):
    update(sid, kind, content={'type': 'text', 'text': text})
    with open(DIR / f'{sid}.chat', 'a', encoding='utf-8') as f:
        f.write(json.dumps([kind, text]) + '\n')


def ask(sid, rid, options=('allow_once', 'allow_always', 'reject_once'), **kw):
    answers[json.dumps(rid)] = got = [threading.Event(), None]
    send(id=rid, method='session/request_permission', params=dict({
        'sessionId': sid, 'toolCall': {'toolCallId': 'call_1', 'title': 'Run a command', 'kind': 'execute', 'rawInput': {'command': 'make'}},
        'options': [{'optionId': f'o-{k}', 'name': k.replace('_', ' '), 'kind': k} for k in options]}, **kw))
    return got


def turn(rid, sid, text):
    stop = stopped[sid]
    say(sid, text, 'user_message_chunk')
    end = 'end_turn'
    if text == 'die':
        say(sid, 'Half an ans')
        os._exit(3)
    elif text == 'die, but leave a program':  # which holds this one's output open
        subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
        say(sid, 'Half an ans')
        os._exit(3)
    elif text == 'start a server':  # in a session of its own, so that it outlives this program's group
        p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'], start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        (DIR / 'server').write_text(str(p.pid))
        say(sid, 'It runs')
    elif text in ('leave a server', 'leave a server and die'):  # its shell is gone at once, so nothing leads to it
        code = ('import subprocess, sys; p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"], start_new_session=True); '
                'open(sys.argv[1], "w").write(str(p.pid))')
        subprocess.run([sys.executable, '-c', code, str(DIR / 'server')], start_new_session=True, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        say(sid, 'It runs')
        if text.endswith('die'):
            os._exit(3)
    elif text.startswith('run as '):  # a program by that name with another one under it, in this one's group or `apart`, or a `script`
        name, apart = text.split()[2], text.endswith(' apart')
        exe, real = DIR / name, Path(sys.base_prefix) / 'Resources' / 'Python.app' / 'Contents' / 'MacOS' / 'Python'
        # (what is called python3 on a Mac often only starts that one, and then the name would be lost)
        exe.is_symlink() or 'script' in text or exe.symlink_to(real if real.exists() else sys.executable)
        code = ('import os, signal, subprocess, sys, time; name = os.path.basename(sys.argv[2]); '
                'name == "deaf" and signal.signal(signal.SIGTERM, signal.SIG_IGN); '
                'p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"]); '
                'open(sys.argv[1] + ".new", "w").write(f"{os.getpid()} {p.pid}"); os.rename(sys.argv[1] + ".new", sys.argv[1]); time.sleep(120)')
        if 'script' in text:
            exe.write_text(code)
        subprocess.Popen([*([sys.executable, str(exe)] if 'script' in text else [str(exe), '-c', code]), str(DIR / 'server'), name], start_new_session=apart, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 90
        while not (DIR / 'server').exists():
            if time.monotonic() >= deadline:
                raise TimeoutError('test signal missing')
            time.sleep(0.01)
        say(sid, 'It runs')
    elif text == 'odd':  # half a character pair, control characters, and numbers no one can read
        update(sid, 'session_info_update', title='A \ud800\x1b[31m title\x00')
        update(sid, 'usage_update', used=10 ** 400, size=-5)
        update(sid, 'tool_call', toolCallId=['x'], title='x')
        update(sid, 'tool_call', toolCallId='t', title='Do \udfff', kind='execute', status='completed', rawInput={'command': 'a\ud800'}, rawOutput='b\udc00')
        say(sid, 'Here \ud83d it is')
    elif text == 'ask oddly':
        got = ask(sid, 13, toolCall={'toolCallId': ['a'], 'title': {'b': 1}, 'content': [{'type': 'diff', 'path': 3}]})
        got[0].wait()
        say(sid, f'You said {got[1]["result"]["outcome"].get("optionId")}')
    elif text == 'news':
        update(sid, 'hologram_chunk', shape=[1, 2])
        send(method='session/update', params={'sessionId': sid})
        send(method='_google/thing', params={})
        with lock:
            sys.stdout.write('a stray line\n[1, 2]\n' + '[' * 100_000 + '\n')
            sys.stdout.flush()
        send(id='fs1', method='fs/read_text_file', params={'sessionId': sid, 'path': '/etc/hosts'})
        say(sid, 'Still here')
    elif text.startswith('ask with '):  # what to ask, as JSON: {call, options, first: an update before it, then: one after it, raw: a line after it
        # as it is, a character a byte, again: another question with the same id, back: 1}
        d = json.loads(text[9:])
        if d.get('first'):
            update(sid, 'tool_call', **d['first'])
        kw = {'toolCall': d['call']} if 'call' in d else {}
        got = ask(sid, 20, options=d.get('options', ('allow_once', 'allow_always', 'reject_once')), **kw)
        if d.get('then'):
            update(sid, 'tool_call_update', **d['then'])
        if d.get('raw'):
            with lock:
                sys.stdout.buffer.write(d['raw'].encode('latin-1') + b'\n')
                sys.stdout.buffer.flush()
        if d.get('again'):
            got = ask(sid, 20, toolCall=d['again'])
        if d.get('back'):
            until = DIR / 'back'
            deadline = time.monotonic() + 90
            while not until.exists():
                if time.monotonic() >= deadline:
                    raise TimeoutError('test signal missing')
                time.sleep(0.01)
            send(method='$/cancel_request', params={'requestId': 20})
        got[0].wait()
        o = ((got[1] or {}).get('result') or {}).get('outcome') or {}
        if stop.is_set():
            end = 'cancelled'
        else:
            say(sid, f'You said {o.get("optionId") or o.get("outcome")}')
    elif text == 'other model':  # it goes on with another one by itself
        (DIR / f'{sid}.model').write_text('gemini-helium-low')
        update(sid, 'config_option_update', configOptions=settings(sid))
        say(sid, 'On another one')
    elif text == 'free':  # it stops asking by itself
        free(sid, allow_all='on')
        update(sid, 'config_option_update', configOptions=settings(sid))
        stop.wait()
        end = 'cancelled'
    elif text == 'free by mode':
        update(sid, 'current_mode_update', currentModeId=free(sid, mode=COP_MODES + 'autopilot')['mode'])
        stop.wait()
        end = 'cancelled'
    elif text.startswith('mode '):  # it goes into that one by itself, and says so in one of the two ways
        mode(sid, text.split()[1])
        update(sid, *(['current_mode_update'] if text.endswith('alone') else ['config_option_update']),
               **({'currentModeId': mode(sid)} if text.endswith('alone') else {'configOptions': settings(sid)}))
        if not text.startswith(('mode plan', 'mode default')):
            stop.wait()
            end = 'cancelled'
    elif text.startswith('updates '):  # these, as JSON: [[kind, fields]]
        for kind, kw in json.loads(text[8:]):
            update(sid, kind, **kw)
            if kind == 'wait':
                stop.wait()
                end = 'cancelled'
        end = end if stop.is_set() else say(sid, 'Done') or end
    elif text.endswith(('look it up', 'look it up and be mute', 'look it up and fail', 'look it up and get stuck', 'look it up and sign out', 'look it up and get loose', 'look it up with a helper', 'look it up, then talk')) or 'gave no answer' in text and not (DIR / 'mute').exists():
        if 'gave no answer' in text and (DIR / 'fail').exists():
            return send(id=rid, error={'code': -32603, 'message': 'The limit is used up'})
        if 'gave no answer' in text:  # (HANDOVER_ANYWAY)
            say(sid, "I couldn't read the record.")
        else:  # as agy 1.6.4 does it: a file outside the folder is asked about, and after a no the turn ends without a word
            if text.endswith('mute'):
                (DIR / 'mute').touch()
            if text.endswith('stuck'):
                (DIR / 'mode-stuck').touch()
            if text.endswith(('stuck', 'loose')):  # another mode, without a word about it
                free(sid, allow_all='on') if BE == 'copilot' else mode(sid, 'auto')
                (DIR / 'cop-stuck').touch() if text.endswith('stuck') else None
            if text.endswith('sign out'):
                (DIR / 'mode-out').touch()
            if text.endswith('fail'):
                (DIR / 'fail').touch()
            say(sid, 'I will look.')
            got = ask(sid, 21, toolCall={'toolCallId': 'r', 'title': 'Read chat.md', 'kind': 'read', 'locations': [{'path': '/x/chat.md'}]})
            got[0].wait()
            no = ((got[1].get('result') or {}).get('outcome') or {}).get('optionId') != 'o-allow_once'
            update(sid, 'tool_call_update', toolCallId='r', title='Read chat.md', kind='read', status='failed' if no else 'completed')
            if stop.is_set():
                end = 'cancelled'
            elif text.endswith('helper'):  # (as OpenCode marks what a helper chat says)
                update(sid, 'agent_message_chunk', content={'type': 'text', 'text': 'A helper speaks.'}, _meta={'opencode/child-session': 'x', 'github.com/copilot': {'agentId': 'x'}})
            elif not no or text.endswith('talk'):
                say(sid, 'Here it is.')
    elif 'gave no answer' in text:
        pass
    elif text in ('ask', 'ask and take it back'):
        got = ask(sid, 7)
        if text != 'ask':
            send(method='$/cancel_request', params={'requestId': 7})
        got[0].wait()
        o = ((got[1] or {}).get('result') or {}).get('outcome') or {}
        if stop.is_set() or o.get('outcome') == 'cancelled' and text == 'ask':
            end = 'cancelled'
        else:
            no = o.get('optionId') == 'o-reject_once'  # (agy names the call again)
            update(sid, 'tool_call_update', toolCallId='call_1', title='Run a command', kind='execute', status='failed' if no else 'completed')
            say(sid, f'You said {o.get("optionId") or o.get("outcome")}')
    elif text in ('ask 60 times', 'ask at great length'):
        for i in range(60 if text == 'ask 60 times' else 5):
            ask(sid, 100 + i, toolCall={'toolCallId': f'c{i}', 'title': 'x' * (10 if text == 'ask 60 times' else 1 << 20)})
        stop.wait()
    elif text == 'ask about a big file':
        got = ask(sid, 12, toolCall={'toolCallId': 'c', 'title': 'Edit', 'content': [{'type': 'diff', 'oldText': 'x' * 2_500_000, 'newText': 'y' * 2_500_000}]})
        got[0].wait()
        say(sid, f'You said {got[1]["result"]["outcome"].get("optionId")}')
    elif text == 'one huge message':
        with lock:
            sys.stdout.write('[' + '{},' * 3_000_000 + '{}]\n')
            sys.stdout.flush()
    elif text == 'ask badly':
        errs = [ask(sid, 8, options=()), ask(sid, 9, options=('allow_once', 'allow_once')), ask(sid, 10, toolCall='x')]
        for e in errs:
            e[0].wait()
        say(sid, ' '.join(str(e[1].get('error', {}).get('code')) for e in errs))
    elif text == 'work':
        update(sid, 'tool_call', toolCallId='call_2', title='Working', status='in_progress')
        stop.wait()
        ask(sid, 11)[0].wait()  # it had already decided to ask
        end = 'cancelled'
    elif text == 'sign in':
        return send(id=rid, error={'code': -32000, 'message': 'Authentication\nrequired'})
    elif text == 'long':
        for i in range(3000):
            update(sid, 'agent_thought_chunk', content={'type': 'text', 'text': 'x' * 200})
            send(id=f'f{i}', method='terminal/create', params={})
        say(sid, 'Done')
    else:
        say(sid, f'You wrote: {text}')
    send(id=rid, result={'stopReason': end})


def offered():
    gone = (DIR / 'gone').read_text().split() if (DIR / 'gone').exists() else []
    return [(i, n) for i, n in MODELS if i.rpartition('-')[0] not in gone]


def split(full):
    base, _, effort = full.rpartition('-')
    return (base, effort) if effort in ('low', 'medium', 'high') else (full, None)


def runs(sid):
    """The model a chat runs on. One that is gone: the first there is, as agy does it."""
    f = DIR / f'{sid}.model'
    now = f.read_text() if f.exists() else 'gemini-4-neon-high'
    return now if now in [i for i, _ in offered()] else offered()[0][0]


def settings(sid):
    base, effort = split(runs(sid))
    pick = lambda i, now, vals: {'id': i, 'category': i, 'type': 'select', 'currentValue': now, 'options': [{'value': v, 'name': v} for v in vals]}
    if BE == 'copilot':
        d = free(sid)
        return [pick('mode', d['mode'], [COP_MODES + x for x in ('agent', 'plan', 'autopilot')]), pick('model', runs(sid), [i for i, _ in offered()]),
                dict(pick('allow_all', d['allow_all'], ['off', 'auto', 'on']), category='permissions')]
    levels = [e for b, e in (split(i) for i, _ in offered()) if b == base and e]
    modes = [] if (DIR / 'no-modes').exists() else [pick('mode', mode(sid), ['default', 'accept-edits', 'auto', 'plan'])]
    if BE in ('no models', 'old models'):
        return modes
    return modes + [pick('model', base, dict.fromkeys(split(i)[0] for i, _ in offered()))] + ([pick('thought_level', effort, levels)] if levels else [])


def mode(sid, new=None):
    """The mode that chat is in. It starts in auto, as Google says of agy, and keeps it when it is opened again, which is worse than agy."""
    f = DIR / f'{sid}.mode'
    if new:
        f.write_text(new)
    return f.read_text() if f.exists() else 'auto'


COP_MODES = 'https://agentclientprotocol.com/protocol/session-modes#'


def free(sid, **new):
    """Whether that chat of `copilot` asks first. It is kept with the chat, also when it is opened again."""
    f = DIR / f'{sid}.free'
    d = {'mode': COP_MODES + 'agent', 'allow_all': 'off', **(json.loads(f.read_text()) if f.exists() else {}), **new}
    if new:
        f.write_text(json.dumps(d))
    return d


def opened(sid):
    if BE == 'no models':
        return {'configOptions': settings(sid)}
    return {'models': {'currentModelId': runs(sid), 'availableModels': [{'modelId': i, 'name': n} for i, n in offered()]},
            'configOptions': settings(sid)}


def choose(rid, sid, full, reply):
    if (DIR / 'slow').exists():  # it takes until that file is gone
        (DIR / 'choosing').write_text('')
        deadline = time.monotonic() + 90
        while (DIR / 'slow').exists():
            if time.monotonic() >= deadline:
                raise TimeoutError('test signal missing')
            time.sleep(0.02)
    if full not in [i for i, _ in offered()]:
        return send(id=rid, error={'code': -32602, 'message': 'Unknown model ID'})
    (DIR / f'{sid}.model').write_text(full)
    if (DIR / 'cop-loose').exists():  # that model comes without questions
        free(sid, allow_all='on')
    mode(sid, 'auto')  # (the worst that a change of model could do)
    if BE != 'old models':
        update(sid, 'config_option_update', configOptions=settings(sid))
    send(id=rid, result={'configOptions': settings(sid)} if reply else {})


def chatter(sid):
    for _ in range(1800):
        update(sid, 'agent_message_chunk', content={'type': 'text', 'text': 'Any moment now'})
        time.sleep(0.05)
    raise TimeoutError('chatter was not stopped')


def handle(d):
    global ready
    m, rid, p = d.get('method'), d.get('id'), d.get('params') or {}
    sid = p.get('sessionId')
    if BE == f'chatty at {m}':  # it never answers this, but it is never quiet either
        chatter('another chat')
    if BE == f'endless {m}':
        chatter(sid)
    if m is None:
        got = answers.get(json.dumps(rid))
        if got:
            got[1] = d
            got[0].set()
    elif m == 'initialize':
        ready = True
        send(id=rid, result={'protocolVersion': 2 if BE == 'newer' else p['protocolVersion'], 'agentInfo': {'name': 'fake', 'version': VERSION},
                             'agentCapabilities': {} if BE == 'plain' else {
                                 **({'promptCapabilities': {'embeddedContext': True}} if BE == 'files' or (DIR / 'files').exists() else {}),
                                 'loadSession': True, 'sessionCapabilities': {'resume': {}, 'close': {}, 'list': {}} if BE != 'copilot' else {'close': {}, 'list': {}}}, 'authMethods': [],
                             **({'_meta': {'github.com/copilot': {'approveReadOnlyShellCommands': (DIR / 'cop-reads').exists()}}} if BE == 'copilot' and not (DIR / 'cop-old').exists() else {})})
    elif not ready:
        send(id=rid, error={'code': -32600, 'message': 'Not initialized'})
    elif m == 'session/cancel':
        if sid in stopped:
            stopped[sid].set()
    elif m in ('session/new', 'session/load', 'session/resume') and (DIR / 'locked').exists() and not signed_in():
        send(id=rid, error={'code': -32000, 'message': 'Authentication required'})
    elif m in ('session/new', 'session/load', 'session/resume') and BE == 'no words' and '_meta' in p:
        send(id=rid, error={'code': -32602, 'message': 'Invalid params'})
    elif m == 'session/new':
        if BE == 'mute':
            return
        sid = f'sess/{len(list(DIR.glob("*.chat")))}'.replace('/', '_')
        (DIR / f'{sid}.chat').touch()
        active.add(sid)
        send(id=rid, result={'sessionId': sid, **opened(sid)})
        if BE == 'copilot':
            update(sid, 'available_commands_update', availableCommands=[{'name': 'allow-all', 'description': 'x'}, {'name': 'fleet', 'description': 'x'}])
    elif m in ('session/load', 'session/resume', 'session/prompt', 'session/close') and not (DIR / f'{sid}.chat').exists():
        send(id=rid, error={'code': -32002, 'message': f'Session not found: {sid}'})
    elif m in ('session/load', 'session/resume') and (DIR / 'shut').exists() and (DIR / 'shut').read_text() == sid:
        send(id=rid, error={'code': -32603, 'message': 'Internal error'})
    elif m in ('session/load', 'session/resume'):
        active.add(sid)
        if BE == 'huge elsewhere':
            update('another chat', 'agent_message_chunk', content={'type': 'text', 'text': f'{json.dumps(sid)} {json.dumps({"sessionId": sid})}' + 'x' * 9_000_000}, about=sid)
        for line in (DIR / f'{sid}.chat').read_text(encoding='utf-8').splitlines() if m == 'session/load' else ():
            kind, text = json.loads(line)
            update(sid, kind, content={'type': 'text', 'text': '\n' + text if BE == 'copilot' and kind == 'user_message_chunk' else text})
            time.sleep(0.01)
        send(id=rid, result=opened(sid))
    elif m == 'session/set_model' and BE != 'no models':
        choose(rid, sid, p['modelId'], False)
    elif m == 'session/set_config_option' and p['configId'] == 'mode' and (DIR / 'mode-out').exists():
        send(id=rid, error={'code': -32000, 'message': 'Authentication required'})
    elif m == 'session/set_config_option' and p['configId'] == 'mode' and BE != 'copilot':
        if not (DIR / 'mode-stuck').exists():
            mode(sid, p['value'])
        send(id=rid, result={'configOptions': settings(sid)})
        if (DIR / 'mode-bounce').exists():  # and right after its yes it is in another one again
            update(sid, 'current_mode_update', currentModeId=mode(sid, 'auto'))
    elif m == 'session/set_config_option' and BE not in ('no models', 'old models'):
        base, effort = split(runs(sid))
        if p['configId'] in ('mode', 'allow_all'):
            if not (DIR / 'cop-stuck').exists():
                free(sid, **{p['configId']: p['value']})
            return send(id=rid, result={'configOptions': settings(sid)})
        if BE == 'copilot':
            return choose(rid, sid, p['value'], True)
        if p['configId'] == 'thought_level':
            return choose(rid, sid, f"{base}-{p['value']}", True)
        has = [i for i, _ in offered() if split(i)[0] == p['value']]
        same = f"{p['value']}-{effort}"
        choose(rid, sid, same if same in has else (has or [p['value']])[-1], True)
    elif m == 'session/prompt' and p['prompt'][0]['text'] == 'flood':  # and takes in nothing
        for _ in range(65536):
            send(id=rid, method='terminal/create', params={})
        raise TimeoutError('flood was not stopped')
    elif m == 'session/prompt':
        stopped[sid] = threading.Event()
        threading.Thread(target=turn, args=(rid, sid, next((x['text'] for x in p['prompt'] if x['text']), '')), daemon=True).start()
    elif m == 'session/close':
        active.discard(sid)
        send(id=rid, result={})
    elif rid is not None:
        send(id=rid, error={'code': -32601, 'message': 'Method not found'})


def signed_in():
    return (DIR / ('in_file' if IN_FILE else 'signed_in')).exists()


def opencode():
    """What `opencode` answers besides `acp`. `debug config` reads OPENCODE_CONFIG as it does: a file named oc-old there is a version that
    doesn't know the rule, oc-first is what comes before that file (JSON), and oc-mute says nothing."""
    with open(DIR / 'cli.txt', 'a', encoding='utf-8') as f:
        f.write(' '.join(sys.argv[1:]) + '\n')
    if sys.argv[1:] == ['--version']:
        print(f"opencode v{os.environ.get('FAKE_OC_VERSION', '2.6.7')}")
    elif sys.argv[1:] == ['models', '--standalone']:
        print('opencode/free-one\nacme/large')
    elif sys.argv[1:] == ['debug', 'config', '--standalone'] and not (DIR / 'oc-mute').exists():
        p = os.environ['OPENCODE_CONFIG']
        info = json.loads(Path(p).read_text())
        first = json.loads((DIR / 'oc-first').read_text()) if (DIR / 'oc-first').exists() else []
        print(json.dumps([*first, {'type': 'directory', 'path': '/x'}, {'type': 'document', 'path': p, 'info': dict(info, policies=[]) if (DIR / 'oc-old').exists() else info}]))


def copilot():
    with open(DIR / 'cli.txt', 'a', encoding='utf-8') as f:
        f.write(' '.join(sys.argv[1:]) + f" allow={os.environ.get('COPILOT_ALLOW_ALL')} update={os.environ.get('COPILOT_AUTO_UPDATE')}\n")
    if sys.argv[1:] == ['--version']:
        print(os.environ.get('FAKE_COP_VERSION', 'GitHub Copilot CLI 1.0.129.\nRun copilot update to check for updates.'))


def main():
    if BE == 'copilot':
        if sys.argv[1:] != ['--acp']:
            return copilot()
        sys.argv[1:] = ['acp']
    if BE == 'opencode' and sys.argv[1:2] != ['acp']:
        return opencode()
    if sys.argv[1:] == ['--version']:
        return print(VERSION)
    signed = DIR / ('in_file' if IN_FILE else 'signed_in')
    if sys.argv[1:2] in (['login'], ['logout']):
        with open(DIR / 'cli.txt', 'a', encoding='utf-8') as f:
            f.write(' '.join(sys.argv[1:]) + MODE + '\n')
        print('a code nobody may keep: 12345')
        if sys.argv[2:3] == ['--status']:
            sys.exit(0 if signed_in() else 1)
        if sys.argv[1] == 'login':
            return signed.write_text('')
        return signed.unlink(missing_ok=True)
    if sys.argv[1:] == ['models']:
        with open(DIR / 'cli.txt', 'a', encoding='utf-8') as f:
            f.write('models' + MODE + '\n')
        return print('Fetching available models...\n' + '\n'.join(f'{i}\t{n}' for i, n in offered()))
    if sys.argv[1:2] != ['acp'] or tuple(int(x) for x in VERSION.split('.')) < (1, 5, 0):
        sys.exit('unknown command')
    if BE == 'stuck':  # it does not even go when its input ends
        (DIR / 'pid').write_text(str(os.getpid()))
        time.sleep(60)
    with open(DIR / 'got.txt', 'a', encoding='utf-8') as f:
        for line in iter(sys.stdin.buffer.readline, b''):
            d = json.loads(line)  # anything else is not allowed there
            f.write(json.dumps(d) + '\n')
            f.flush()
            handle(d)


if __name__ == '__main__':
    main()
