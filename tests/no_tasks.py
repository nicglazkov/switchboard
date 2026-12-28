"""The tests never reach the programs that change this computer: Windows' tasks, launchd, systemd, its keychain, its
screen, its name on the network and what installs programs.

Switchboard's own task has the same name in a test as on a real computer, and SB_HOME moves only the folders. So a
run on a computer that has Switchboard would replace, start or delete the real one. For the length of a run each of
these programs is a stand-in that does nothing, writes down what it was asked, and says it went fine (a question
finds nothing):

- in this process and in every Python that a test starts, through subprocess
- in the shells that a test starts, through a folder that comes before the computer's own on PATH, also when the
  test gives the program an environment of its own or has cleared this one

A stand-in that a test makes itself, anywhere in the run's temp folder, is used as before.

A test that asks for one of these programs without a stand-in of its own fails. One that means to says so first, with
expect('systemctl').

Tailscale has a stand-in too, which knows no addresses. Asking it changes nothing, and every server that a test starts asks
it, so that fails no test. The real one is the person's own VPN, and on a Mac the command is the app itself.

Claude Code, Codex and Antigravity are never found or started where the person has them (on PATH, in Homebrew's folder, in
~/.local/bin, under nvm): they are signed in and cost money, and what a test finds would depend on the computer. Only one
inside the run's temp folder is there. A shell script that a test runs still sees them, so it gets a PATH of its own.

On Windows, os.kill(pid, 0) is no question: it's Ctrl+C to every program on the console, and 1 is Ctrl+Break. A test that
runs the code of the other systems there asks one all the same, so here it gets the answer it would get on those. Code that
knows it's on Windows (its IS_WIN is true) must not ask: that fails the test, also when the code swallows the error.

Not stopped: a compiled program, a PowerShell or a shell that starts one by its full path, and `python -I`.
"""
import ntpath
import os
import pathlib
import shutil
import stat
import subprocess
import sys

_LSTAT = os.lstat
_READLINK = os.readlink

KEY = 'SB_TESTS_NO_TASKS'  # the folder with the stand-ins, for the programs a test starts
TOOLS = ('schtasks', 'wscript', 'launchctl', 'systemctl', 'systemd-run', 'loginctl', 'crontab', 'security', 'secret-tool',
         'open', 'dns-sd', 'avahi-publish-service', 'uv', 'winget', 'brew')
ONLY_ASKED = ('tailscale',)  # a test may ask these
AGENTS = ('claude', 'codex', 'agy', 'opencode', 'copilot')
ASKED = 'asked.txt'
KILL = 'os.kill'  # in there for a signal to the whole console (kill_there)
SH = '#!/bin/sh\necho "{0} $*" >> "$(dirname "$0")/' + ASKED + '"\ncase "$*" in */[Qq]uery*) exit 1 ;; esac\n'
CMD = '@echo {0} %*>>"%~dp0' + ASKED + '"\r\n@echo %* | find /i "/query" >nul && exit /b 1\r\n@exit /b 0\r\n'
folder = None  # the same folder, for this process: a test may clear its environment
_read = 0  # how much of asked.txt has been looked at
_expected = set()


def tool(args):
    """Which of these programs a command starts, or None."""
    first = args if isinstance(args, (str, bytes, os.PathLike)) else next(iter(args), '')
    first = os.fsdecode(first)
    if isinstance(args, str) and os.name == 'nt':  # there a whole command line can be one text
        first = first[1:].split('"')[0] if first.startswith('"') else first.split(' ')[0]
    name = ntpath.basename(first).lower()
    name = name[:-4] if name.endswith('.exe') else name
    return (name, first) if name in TOOLS + ONLY_ASKED else None


def _in_run(path):
    """In the run's temp folder: a test's own stand-in, or one from this file."""
    return bool(path) and _real(path).startswith(_real(os.path.dirname(folder)) + os.sep)


def of_a_test(first, env):
    if not os.path.dirname(first):
        if os.name == 'nt':
            return False  # Windows looks in its own folder before PATH
        first = shutil.which(first, path=os.pathsep.join(os.get_exec_path(env))) or ''  # (as Popen looks for it)
    return _in_run(first)


def _agent(name):
    name, end = ntpath.splitext(ntpath.basename(name).lower())
    return name in AGENTS and end in ('', '.exe', '.cmd', '.bat', '.ps1')


def _real_safe(path):
    """Resolve symlinks with the saved real os.lstat/os.readlink when a test has mocked os.lstat."""
    cur = os.path.abspath(path)
    if os.name == 'nt':
        return cur
    seen = set()
    for _ in range(40):
        parts = cur.split(os.sep)
        built = os.sep
        followed = False
        for i, part in enumerate(parts[1:], 1):
            if not part or part == '.':
                continue
            cand = os.path.join(built, part)
            try:
                st = _LSTAT(cand)
            except OSError:
                built = os.path.join(built, *parts[i:])
                break
            if stat.S_ISLNK(st.st_mode):
                if cand in seen:
                    return cur
                seen.add(cand)
                try:
                    target = _READLINK(cand)
                except OSError:
                    return cur
                rest = parts[i + 1:]
                base = target if os.path.isabs(target) else os.path.join(built, target)
                cur = os.path.normpath(os.path.join(base, *rest))
                followed = True
                break
            built = cand
        if not followed:
            return built
    return cur


def _real(path):
    """Where that really is. Over ssh, Windows may refuse to follow somebody's folder link (WinError 448): then its own place."""
    try:
        return os.path.realpath(path)
    except TypeError:
        return _real_safe(path)
    except OSError:
        return os.path.abspath(path)


def hidden(path):
    """Whether that is the person's own Claude Code, Codex or Antigravity: one of these names outside the run's folder. A link
    in there counts as the test's, wherever it leads."""
    if not isinstance(path, (str, bytes, os.PathLike)):
        return False  # an open file's number
    path = os.fsdecode(path)
    if not _agent(path):
        return False
    top, at = _real(os.path.dirname(folder)), _real(os.path.dirname(os.path.abspath(path)))
    return not (at + os.sep).startswith(top + os.sep)


def hide_agents():
    """The ways the helper and the server look for a program say that those aren't there."""
    def unless(real, gone):
        def look(path, *a, **kw):
            return gone if hidden(path) else real(path, *a, **kw)
        return look

    def which(cmd, *a, **kw):
        got = real_which(cmd, *a, **kw)
        return None if got and hidden(got) else got
    real_which, shutil.which = shutil.which, which
    os.path.isfile, os.path.exists = unless(os.path.isfile, False), unless(os.path.exists, False)
    pathlib.Path.is_file, pathlib.Path.exists = unless(pathlib.Path.is_file, False), unless(pathlib.Path.exists, False)


def agent_there(args, env, cwd):
    """The person's own agent that this command would start, or None."""
    first = args if isinstance(args, (str, bytes, os.PathLike)) else next(iter(args), '')
    first = os.fsdecode(first)
    if isinstance(args, str) and os.name == 'nt':
        first = first[1:].split('"')[0] if first.startswith('"') else first.split(' ')[0]
    if not _agent(first):
        return None
    if os.path.dirname(first):
        return first if hidden(os.path.join(os.fsdecode(cwd or ''), first)) else None
    return None if shutil.which(first, path=os.pathsep.join(os.get_exec_path(env))) else first


def guarded(env):
    """That environment with the stand-ins in it: after a test's own folders on PATH, before the computer's."""
    env = dict(env)
    name = {k.upper(): k for k in env if isinstance(k, str)}.get if os.name == 'nt' else lambda k, other: k
    path, python = name('PATH', 'PATH'), name('PYTHONPATH', 'PYTHONPATH')
    dirs = [p for p in env.get(path, '' if os.name == 'nt' else os.defpath).split(os.pathsep) if p != folder]
    at = next((i for i, p in enumerate(dirs) if not _in_run(p)), len(dirs))
    env[path] = os.pathsep.join(dirs[:at] + [folder] + dirs[at:])
    env[python] = os.pathsep.join([folder] + [p for p in env.get(python, '').split(os.pathsep) if p and p != folder])
    env[KEY] = folder
    return env


def there(pid):
    """Windows: does this process run?"""
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL('kernel32', use_last_error=True)
    k.OpenProcess.restype, k.OpenProcess.argtypes = wintypes.HANDLE, (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
    k.GetExitCodeProcess.argtypes, k.CloseHandle.argtypes = (wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)), (wintypes.HANDLE,)
    h = k.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not h:
        return ctypes.get_last_error() == 5  # access denied: it's there
    try:
        code = wintypes.DWORD()
        return bool(k.GetExitCodeProcess(h, ctypes.byref(code))) and code.value == 259  # STILL_ACTIVE
    finally:
        k.CloseHandle(h)


def kill_there(real, there=there):
    """os.kill for Windows, without the two numbers that go to the whole console."""
    def kill(pid, sig):
        if sig == 1 or sig == 0 and sys._getframe(1).f_globals.get('IS_WIN'):
            with open(os.path.join(folder, ASKED), 'a', encoding='utf-8') as f:
                f.write(f'{KILL} {pid} {sig}\n')
            raise AssertionError(f'os.kill(pid, {sig}) goes to the whole console on Windows (tests/no_tasks.py stopped it)')
        if sig != 0:
            return real(pid, sig)
        if not there(pid):
            raise ProcessLookupError(3, 'No such process')
    kill.no_tasks = True
    return kill


def guard():
    if os.name == 'nt' and not getattr(os.kill, 'no_tasks', False):
        os.kill = kill_there(os.kill)
    real = subprocess.Popen.__init__
    if getattr(real, 'no_tasks', False):
        return  # imported under a second name
    hide_agents()

    def init(self, args, *a, **kw):
        env = guarded(os.environ if kw.get('env') is None else kw['env'])
        if kw.get('env') is not None or env != dict(os.environ):
            kw['env'] = env
        mine = None if kw.get('shell') else agent_there(kw.get('executable') or args, env, kw.get('cwd'))
        if mine:
            raise FileNotFoundError(2, 'No such file or directory (hidden from the tests, tests/no_tasks.py)', mine)
        found = None if kw.get('shell') else tool(kw.get('executable') or args)
        if found and not of_a_test(found[1], env):
            if isinstance(args, str):
                rest = args.partition(found[1])[2].lstrip('"').split()
            else:
                rest = [] if isinstance(args, (bytes, os.PathLike)) else [os.fsdecode(x) for x in list(args)[1:]]
            said = ' '.join([found[0]] + rest).replace('\n', ' ')
            with open(os.path.join(folder, ASKED), 'a', encoding='utf-8') as f:
                f.write(said + '\n')
            kw.pop('executable', None)
            args = [sys.executable, '-I', '-S', '-c', f'raise SystemExit({int("/query" in said.lower())})']
        real(self, args, *a, **kw)
    init.no_tasks, init.__wrapped__ = True, real
    subprocess.Popen.__init__ = init


def expect(*tools):
    """The test that runs now means to ask for these programs, and has no stand-in of its own for them."""
    _expected.update(tools)


def unexpected():
    """What was asked since the last look, without what the test that runs now expects."""
    global _read
    try:
        with open(os.path.join(folder, ASKED), 'rb') as f:
            f.seek(_read)
            new = f.read()
    except OSError:
        return []
    _read += len(new)
    return [x for x in new.decode('utf-8', 'replace').splitlines() if x.split(' ')[0] in (*TOOLS, KILL) and x.split(' ')[0] not in _expected]


def _check(when):
    got = unexpected()
    if got:
        raise AssertionError(f'{when} asked for a program that changes this computer (tests/no_tasks.py stopped it): '
                             + '; '.join(got))


def watch():
    """Every test that asks for one of these programs unexpectedly fails, and so does a run where it happens after
    the last test."""
    import unittest
    run, stop = unittest.TestCase.run, unittest.TestResult.stopTestRun

    def checked_run(self, result=None):
        _expected.clear()
        self.addCleanup(_check, 'This test, or something left running by one before it,')  # the first added runs last
        return run(self, result)

    def checked_stop(self):
        _expected.clear()
        try:
            _check('Something left running after the last test')
        except AssertionError:
            self.addError(unittest.suite._ErrorHolder('the end of the run'), sys.exc_info())
        stop(self)
    unittest.TestCase.run, unittest.TestResult.stopTestRun = checked_run, checked_stop


def use():
    global folder
    folder = os.environ.get(KEY, '')
    first = not os.path.isdir(folder)
    if first:
        folder = os.environ[KEY] = os.path.join(os.environ['SB_TESTS_TMP'], 'no-tasks')
        os.makedirs(folder, exist_ok=True)
        for t in TOOLS + ONLY_ASKED:
            if not shutil.which(t):
                continue  # not on this computer, and a test may ask whether it is
            p = os.path.join(folder, t + ('.cmd' if os.name == 'nt' else ''))
            with open(p, 'w', encoding='ascii', newline='') as f:
                f.write((CMD if os.name == 'nt' else SH).format(t))
            os.chmod(p, 0o755)
        shutil.copyfile(os.path.abspath(__file__), os.path.join(folder, 'sitecustomize.py'))  # each Python reads it as it starts
        for k in ('PATH', 'PYTHONPATH'):
            os.environ[k] = os.pathsep.join([folder] + ([os.environ[k]] if os.environ.get(k) else []))
    guard()
    if first:  # the run itself, not a program that a test started
        watch()


use()
