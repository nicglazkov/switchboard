import atexit, collections, functools, json, os, random, socket, sys, tempfile, importlib, threading, time
from pathlib import Path
from unittest import mock

try:  # one temp folder for the run (temproot.py) and no real tasks (no_tasks.py), also for a test file run by itself
    from tests import temproot, no_tasks  # noqa: F401
except ImportError:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import temproot, no_tasks  # noqa: F401,E401

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))

_ours = {}
PORTS = range(30000, 32000)
_held = collections.deque()
atexit.register(lambda: [s.close() for s in _held])


def free_port(*, lease=None):
    """A port for a server that is started later. Not one from the system's own range (32768 and up on Linux): any
    connection or other test may be given that one before the server is up. Its UDP twin stays bound here for a while,
    so that the test files running beside this one do not pick it too. The Rust tests (keys_tests.rs) take theirs from
    20000 to 29999 and keep them in another way, which can't be seen here, so these come from above that."""
    for port in random.SystemRandom().sample(PORTS, 200):
        twin = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            twin.bind(('127.0.0.1', port))
            with socket.socket() as s:
                # The installer's check binds all interfaces. A loopback-only
                # probe misses listeners bound to a different address.
                s.bind(('0.0.0.0' if lease is not None else '127.0.0.1', port))
        except OSError:
            twin.close()
            continue
        if lease is not None:
            lease(twin.close)
            return port
        _held.append(twin)
        if len(_held) > 40:
            _held.popleft().close()
        return port
    raise OSError('no free port')


def net_path(p):
    """p as a path on another computer that still leads here, so that a link which is followed shows: Linux and macOS open
    //x as /x, and Windows shares its own drives."""
    p = str(p)
    return rf'\\localhost\{p[0]}${p[2:]}' if os.name == 'nt' else '/' + p


def _asks_schtasks(real):
    @functools.wraps(real)
    def fn(*a, **kw):
        no_tasks.expect('schtasks')
        return real(*a, **kw)
    return fn


def fresh_sb(tmp):
    """Import sb with SB_HOME pointed at a temp dir. Nothing of the computer the tests run on is read: its Claude
    folder, its paired name and the terminal this run was started from all stay out (a test that sets one of these
    itself keeps its own value)."""
    os.environ['SB_HOME'] = str(Path(tmp) / 'sbhome')
    os.environ.pop('SB_INTERNAL', None)
    os.environ.pop('SSH_ORIGINAL_COMMAND', None)
    for k, v in (('SB_CLAUDE_DIR', Path(tmp) / 'no-claude'), ('SB_CLAUDE_JSON', Path(tmp) / 'no-claude.json'),
                 ('SB_NODE_JSON', Path(tmp) / '.config' / 'switchboard' / 'node.json')):
        if os.environ.get(k) in (None, _ours.get(k)):
            os.environ[k] = _ours[k] = str(v)
    import sb
    sb = importlib.reload(sb)
    sb.spawn_ask = lambda *a: None  # tests never start a real Haiku pass; test_ask swaps in its own
    sb.spawn_codex_default = lambda: None  # nor ask a real Codex whether it is signed in
    for name in ('install', 'uninstall'):  # on Windows they make and delete Switchboard's task
        setattr(sb, name, _asks_schtasks(getattr(sb, name)))
    return sb

def sb_options(sb, **on):
    """Turn opt-in settings on (or off) on this agent, as the server's poll would (server/options.py)."""
    sb.remember_identity({'options': dict({k: False for k in sb.OPTION_KEYS}, **on)})

def job_app(*a, **kw):
    """A server.App that also says when it is through with a job (job_over)."""
    import server

    class JobApp(server.App):
        def _finish(self, jid, res):
            try:
                super()._finish(jid, res)
            finally:
                self.__dict__.setdefault('over', []).append(jid)  # (here, not in __init__: a job can end inside it)
    return JobApp(*a, **kw)

def job_over(app, jid, secs=30):
    """The job, once the server is through with it. Its state says done first, and only then is jobs.json written, who
    started the chat recorded and the phone told, all on the job's own thread. A test that goes by the state alone
    looks for those before they are there whenever the computer is busy. None: it did not end."""
    end = time.monotonic() + secs
    while jid not in app.__dict__.get('over', ()):
        if time.monotonic() > end:
            return None
        time.sleep(0.005)
    return app.jobs[jid]


def stand_in_claude(folder):
    """The command of a program in folder that is called claude and does nothing for five minutes. On Linux it's this Python:
    the sleep of newer systems (Ubuntu 26.04, BusyBox) is one program for many commands, which goes by the name it is called
    with and ends at once as claude. A Mac's Python starts itself again under another name, but its sleep doesn't mind."""
    exe, wait = Path(folder) / 'claude', Path(folder) / 'wait.py'
    if sys.platform.startswith('linux'):
        exe.symlink_to(sys.executable)
        wait.write_text('import time\ntime.sleep(300)\n')
        return [str(exe), str(wait)]
    exe.symlink_to('/bin/sleep')
    return [str(exe), '300']


def hub_says(reaper, opened=()):
    """What the hub says is open, as if it had said so for a long while."""
    reaper.opened = lambda: set(opened)
    settled(reaper)


def settled(reaper):
    reaper._since, reaper._heard_at, reaper._out = float('-inf'), float('inf'), {}


def shut_dir(test, d):
    """From now on this process can't write in d, as when an administrator made it over SSH."""
    import subprocess, unittest
    if os.name == 'nt':
        icacls = lambda *a: subprocess.run(['icacls', str(d), *a], check=True, capture_output=True)
        test.addCleanup(icacls, '/remove:d', '*S-1-1-0')
        icacls('/deny', '*S-1-1-0:(RD,WD,AD)')
    else:
        if os.geteuid() == 0:
            raise unittest.SkipTest('root can write everywhere')
        test.addCleanup(d.chmod, 0o700)
        d.chmod(0)
    try:
        (d / 'try').touch()
    except PermissionError:
        return
    test.fail(f'{d} can still be written to')


def until(test, what='', secs=30):
    """Waits for something to happen, and gives what `test` gave. Never sleep a moment and then expect it to be there:
    a busy computer takes longer."""
    end = time.monotonic() + secs
    while True:
        got = test()
        if got:
            return got
        if time.monotonic() > end:
            raise AssertionError(f'never happened: {what or test}')
        time.sleep(0.005)

class ObservedLock:
    """Wrap a lock so a test can wait for another thread to try taking it."""
    def __init__(self, lock):
        self.lock = lock
        self.changed = threading.Condition()
        self.blocked = 0

    def __enter__(self):
        if not self.lock.acquire(blocking=False):
            with self.changed:
                self.blocked += 1
                self.changed.notify_all()
            self.lock.acquire()

    def __exit__(self, *args):
        self.lock.release()

    def wait_for_contention(self, count=1):
        with self.changed:
            if not self.changed.wait_for(lambda: self.blocked >= count, timeout=10):
                raise AssertionError(f'Expected {count} blocked lock attempts, saw {self.blocked}')


class Waits(list):
    """What a module's code waits for, in place of a clock: while this is on, each Event.wait() of the module `m` adds
    (the time it would have waited at most, whether the event came)."""
    def __init__(self, m):
        self.m, self.real = m, m.threading

    def __enter__(self):
        import threading, types
        log = self

        class Event(threading.Event):
            def wait(self, timeout=None):
                came = super().wait(timeout)
                log.append((timeout, came))
                return came
        self.m.threading = types.SimpleNamespace(**dict(vars(threading), Event=Event))
        return self

    def __exit__(self, *a):
        self.m.threading = self.real

def entry(kind, ts, **kw):
    d = {'type': kind, 'timestamp': ts, 'sessionId': 'S1'}
    d.update(kw)
    return d

def user(ts, text, **kw):
    return entry('user', ts, message={'role': 'user', 'content': text}, origin={'kind': 'human'}, **kw)

def assistant(ts, text=None, usage=None, tools=(), model='claude-opus-5-5', side=False):
    content = []
    if text: content.append({'type': 'text', 'text': text})
    for name, inp in tools: content.append({'type': 'tool_use', 'name': name, 'input': inp})
    return entry('assistant', ts, isSidechain=side, message={'role': 'assistant', 'model': model, 'content': content,
                 'usage': usage or {'input_tokens': 2, 'cache_creation_input_tokens': 100, 'cache_read_input_tokens': 1000, 'output_tokens': 50}})

def write_transcript(tmp, rows, name='t.jsonl'):
    p = Path(tmp) / name
    with open(p, 'w') as f:
        for r in rows: f.write(json.dumps(r) + '\n')
    return str(p)


def curl_sent(stdin):
    """What a push hands to curl on standard input (server/apns.py): ([header, ...], the body as JSON or None, address)."""
    got = [line.split(' = ', 1) for line in stdin.splitlines()]
    vals = lambda name: [json.loads(v) for k, v in got if k == name]  # curl quotes these as JSON does, for what a push holds
    return vals('header'), json.loads((vals('data') or ['null'])[0]), vals('url')[0]


def server_main(server, cfg, state, app):
    """Runs the server's main() with these folders, up to where it makes its App (`app` stands in for that). What main()
    sets up for the whole program is undone: its filter for repeated log lines would keep back another test's line when
    the test before it logged the same one, and the thread that watches the logs never ends."""
    env = {'SWITCHBOARD_CONFIG_DIR': str(cfg), 'SWITCHBOARD_STATE_DIR': str(state)}
    with mock.patch.dict(os.environ, env), mock.patch.object(server, 'App', app), mock.patch.object(server, 'REPEATS', None), \
            mock.patch.object(server.logfile, 'keep'):
        server.main()


def fixture_symlink(target, link, *, target_is_directory=False):
    """Try the fixture itself, including the volume, target type and account."""
    try:
        os.symlink(target, link, target_is_directory=target_is_directory)
    except OSError as e:
        if os.name != 'nt' or getattr(e, 'winerror', None) not in (5, 1314):
            raise
        from unittest import SkipTest
        kind = 'directory' if target_is_directory else 'file'
        raise SkipTest(f'Windows denied this {kind} symbolic link (error {e.winerror}).') from e


def require_junction(parent):
    if os.name != 'nt':
        return
    import _winapi
    with tempfile.TemporaryDirectory(dir=str(parent)) as d:
        target, link = Path(d, 'folder'), Path(d, 'link')
        target.mkdir()
        try:
            _winapi.CreateJunction(str(target), str(link))
        except OSError as e:
            if getattr(e, 'winerror', None) not in (1, 5, 50, 1314):
                raise
            from unittest import SkipTest
            raise SkipTest(f'Windows denied a local directory junction (error {e.winerror}).') from e
        if not link.samefile(target):
            raise AssertionError('The new junction does not point to its target.')


def check_shell_denial(result, shell):
    """Only use the failed fixture command's own signal pipe diagnostic."""
    import re
    from unittest import SkipTest
    if os.name != 'nt' or not result.returncode:
        return
    err = result.stderr or ''
    if isinstance(err, bytes):
        err = err.decode('utf-8', 'replace')
    if re.search(r"couldn't create signal pipe, Win32 error 5\s*$", err, re.MULTILINE):
        raise SkipTest(f'Windows denied {shell} its signal pipe.')


def require_named_pipe():
    from contextlib import ExitStack
    from multiprocessing.connection import Listener, Client
    from unittest import SkipTest
    address = r'\\.\pipe\SwitchboardCodex-' + os.urandom(10).hex()
    with ExitStack() as stack:
        try:
            listener = stack.enter_context(Listener(address, family='AF_PIPE'))
            stack.enter_context(Client(address, family='AF_PIPE'))
            stack.enter_context(listener.accept())
        except PermissionError as e:
            if getattr(e, 'winerror', None) != 5:
                raise
            raise SkipTest('Windows denied a local named pipe connection.') from e


# Only the disposable host joins a job. Assigning another process from the
# test runner needs different rights. Never put the runner itself in a job.
_JOB_CHECK = """
import ctypes, sys
from ctypes import wintypes as w
kernel = ctypes.WinDLL('kernel32', use_last_error=True)
kernel.CreateJobObjectW.restype = kernel.GetCurrentProcess.restype = w.HANDLE
kernel.CreateJobObjectW.argtypes = (ctypes.c_void_p, w.LPCWSTR)
kernel.AssignProcessToJobObject.argtypes = (w.HANDLE, w.HANDLE)
ctypes.set_last_error(0)
job = kernel.CreateJobObjectW(None, sys.argv[1] or None)
if job and ctypes.get_last_error() == 183:
    raise ctypes.WinError(183)
if not job or not kernel.AssignProcessToJobObject(job, kernel.GetCurrentProcess()):
    err = ctypes.get_last_error()
    if err == 5:
        sys.exit(73)
    raise ctypes.WinError(err)
"""


def require_job(*, codex=False):
    import subprocess
    from unittest import SkipTest
    name = 'Global\\SwitchboardCodex-' + os.urandom(10).hex() if codex else ''
    r = subprocess.run([sys.executable, '-c', _JOB_CHECK, name], timeout=15,
                       creationflags=0x208 if codex else 0)
    if r.returncode == 73:
        raise SkipTest('Windows denied a host creating or joining its own job.')
    r.check_returncode()


def require_window_list():
    import ctypes
    from ctypes import wintypes
    from unittest import SkipTest
    callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user = ctypes.WinDLL('user32', use_last_error=True)
    ctypes.set_last_error(0)
    if not user.EnumWindows(callback(lambda *_: True), 0):
        err = ctypes.get_last_error()
        if err == 5:
            raise SkipTest('Windows denied desktop window enumeration.')
        raise ctypes.WinError(err)


def require_process_list(pid):
    import subprocess
    from unittest import SkipTest
    r = subprocess.run(['tasklist', '/FI', f'PID eq {pid}', '/FO', 'CSV', '/NH'],
                       capture_output=True, timeout=15)
    if r.returncode and not r.stdout.strip() and r.stderr.strip().lower() == b'error: access is denied.':
        raise SkipTest('Windows denied tasklist access to the listener.')
    r.check_returncode()


_CHILD_TEMP = """
import errno, os, shutil, sys, tempfile
owner = sys.argv[1] == 'owner'
root = None
denied = False
try:
    root = tempfile.mkdtemp(prefix='sbt-' if owner else 'tmp')
    if not owner:
        os.mkdir(os.path.join(root, 'docs'))
    path = os.path.join(root, '.sbt-pid' if owner else 'branding.toml')
    with open(path, 'wb') as f:
        f.write(b'1')
    with open(path, 'rb') as f:
        if f.read() != b'1':
            raise RuntimeError('temporary file did not round trip')
except PermissionError as exc:
    winerror = getattr(exc, 'winerror', None)
    if winerror != 5 and not (winerror is None and exc.errno == errno.EACCES):
        raise
    denied = True
finally:
    if root is not None:
        shutil.rmtree(root, ignore_errors=denied)
if denied:
    print('child temp denied')
"""


def require_child_temp(env, *, owner=False):
    """Probe only a failed child, under its own temp parent. Never cache across fixtures."""
    if os.name != 'nt':
        return
    import subprocess
    from unittest import SkipTest
    result = subprocess.run([sys.executable, '-c', _CHILD_TEMP, 'owner' if owner else 'export'],
                            env=env, stdout=subprocess.PIPE, text=True, timeout=15, check=True)
    if result.stdout == 'child temp denied\n':
        raise SkipTest('Windows denied a child process access to its own temporary folder.')


def require_wmi(pid):
    import subprocess
    from unittest import SkipTest
    query = ("try { "
             f"$p = Get-CimInstance Win32_Process -Filter 'ProcessId={int(pid)}' -ErrorAction Stop; "
             "} catch { if ($_.CategoryInfo.Category -eq 'PermissionDenied' -or "
             "$_.Exception.HResult -in -2147024891,-2147217405) { exit 73 }; throw }; "
             "if (!$p.CommandLine) { exit 1 }")
    r = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', query],
                       capture_output=True, timeout=20)
    if r.returncode == 73:
        raise SkipTest('Windows denied CIM access to the child command line.')
    r.check_returncode()


def installer_bash():
    import shutil
    if os.name == 'nt':
        git = shutil.which('git')
        if git:
            candidate = Path(git).parent.parent / 'bin' / 'bash.exe'
            if candidate.is_file():
                return str(candidate)
        candidate = Path(os.environ.get('ProgramFiles', 'C:/Program Files')) / 'Git/bin/bash.exe'
        if candidate.is_file():
            return str(candidate)
    return shutil.which('bash') or 'bash'


def run_installer_bash(command, **kwargs):
    import subprocess
    from unittest import SkipTest
    bash = installer_bash()
    try:
        result = subprocess.run([bash, '-c', command], **kwargs)
    except FileNotFoundError:
        if os.name != 'nt' or bash != 'bash' or 'cwd' in kwargs and not os.path.isdir(kwargs['cwd']):
            raise
        raise SkipTest('Windows could not find Bash for the installer test.')
    check_shell_denial(result, 'Bash')
    return result
