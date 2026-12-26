"""One temp folder for a whole test run, removed when the run ends.

The tests make a few thousand temp folders a run and most never remove theirs. On a computer where the suite
runs often they pile up in the system's temp folder: one held 109,000 of them after a week, and everything that
lists that folder slowed down, Switchboard's own agent included. So every temp folder a run makes goes inside
one folder of the run's own, and that one is removed at exit. Programs the tests start get it too.

A run that is killed (a timeout, Ctrl-C twice, a cancelled CI job) never reaches its exit, and its folder with
everything in it stayed for good. So each run writes its process id into its folder, and the next run removes
the folders of runs that are no longer there.

The programs a run started can outlast it too: an installer that a test runs goes on when only the test is killed, and
the server and hub it starts are on their own from the start. A run ends the ones it still has as it ends, and those of
runs that are gone as it begins. The proof is a mark in the environment they were started with, which says what run it
was. A folder's name in a command line proves nothing: a chat can have it in its prompt. What isn't proven is left alone
and named. Only Linux shows a program's environment for sure, so elsewhere nothing is ended here (`cannot` says why).
"""
import atexit
import ctypes
import errno
import io
import os
import re
import shutil
import signal
import sys
import tempfile
import time

KEY = 'SB_TESTS_TMP'
MARK = 'SB_TESTS_RUN'  # the run a program belongs to: <its process id>.<when that started>.<its pid namespace>.<random>
BOX = 'SB_TESTS_BOX'  # and the folder of the one test, where that ends its own
PREFIX = 'sbt-'
OWNER = '.sbt-pid'
ORPHAN_AGE = 86400  # a folder that does not say whose it is, or whose owner cannot be asked about: a day


def _alive(pid):
    """Whether that process is still there. True when it cannot be told (never remove a live run's folder)."""
    if os.name == 'nt':
        return True  # os.kill there ends the process; the folder's age decides instead
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except OSError:
        return True  # there, and someone else's
    return True


def _stat(pid):
    """What /proc says of a process after its name: its parent is [1], its terminal [4] and when it started [19]."""
    with open(f'/proc/{pid}/stat', encoding='utf-8', errors='replace') as f:
        return f.read().rpartition(')')[2].split()


def _space(pid='self'):
    """Its pid namespace. In another one (a container) the same number is another process."""
    return re.sub(r'\D', '', os.readlink(f'/proc/{pid}/ns/pid'))


def _env(pid):
    """What it was started with. {} when that can't be read."""
    try:
        with open(f'/proc/{pid}/environ', 'rb') as f:
            return dict(x.decode('utf-8', 'surrogateescape').split('=', 1) for x in f.read().split(b'\0') if b'=' in x)
    except OSError:
        return {}


def _going(folder):
    """Whether the run whose folder this is still goes, as far as anybody can see."""
    try:
        with open(os.path.join(folder, OWNER), encoding='ascii') as f:
            return _alive(int(f.read().strip()))
    except (OSError, ValueError):
        return False


def new_mark():
    try:
        return f'{os.getpid()}.{_stat("self")[19]}.{_space()}.{os.urandom(8).hex()}'
    except (OSError, IndexError):
        return ''


def _gone(mark):
    """Whether the run with this mark is over for sure: its process isn't there any more, in this same namespace."""
    m = re.fullmatch(r'(\d+)\.(\d+)\.(\d+)\.[0-9a-f]{16}', mark)
    try:
        return bool(m) and m[3] == _space() and _stat(m[1])[19] != m[2]
    except (FileNotFoundError, ProcessLookupError):
        return True
    except (OSError, IndexError):
        return False


def _others():
    """This user's processes, without this one and what it was started by."""
    above, me = set(), os.getpid()
    while me and me not in above:
        above.add(me)
        try:
            me = int(_stat(me)[1])
        except (OSError, IndexError, ValueError):
            break
    out = []
    for n in os.listdir('/proc') if os.path.exists('/proc/self/environ') else ():
        try:
            if n.isdigit() and int(n) not in above and os.stat(f'/proc/{n}').st_uid == os.getuid():
                out.append(int(n))
        except OSError:
            pass
    return out


def _syscall(number, *args):
    """One of Linux's own calls, which have the same number on these two. Python only has its own function for it when it
    was built on a new enough Linux, and the 3.9 that uv installs was not."""
    if os.uname().machine not in ('x86_64', 'aarch64'):
        raise OSError(errno.ENOSYS, os.strerror(errno.ENOSYS))
    call = ctypes.CDLL(None, use_errno=True).syscall
    call.restype = ctypes.c_long
    got = call(*map(ctypes.c_long, (number, *args)))
    if got < 0:
        raise OSError(ctypes.get_errno(), os.strerror(ctypes.get_errno()))
    return got


def _hold(pid):
    """A handle on that process, which never becomes another one's as its number can."""
    own = getattr(os, 'pidfd_open', None)
    return own(pid) if own else _syscall(434, pid, 0)


def _signal(fd, sig):
    own = getattr(signal, 'pidfd_send_signal', None)
    own(fd, sig) if own else _syscall(424, fd, sig, 0, 0)


def cannot():
    """Why nothing can be ended on this computer, or '' when it can: only what a run surely started is, and only through
    a handle on it."""
    if not sys.platform.startswith('linux'):
        return 'only Linux shows what a program was started with'
    if not new_mark() or not _env('self'):
        return 'this computer does not show what a program was started with'
    try:
        fd = _hold(os.getpid())
        try:
            _signal(fd, 0)  # only asks whether it may
        finally:
            os.close(fd)
    except OSError as e:
        return f'this computer gives no handle on a process ({e.strerror}), so another one could be ended by mistake'
    return ''


def _end(ours):
    """End every process that `ours` is sure of, and what they start meanwhile."""
    if cannot():
        return
    for _ in range(100):
        found = False
        for pid in _others():
            try:
                if not ours(pid):
                    continue
                fd = _hold(pid)
            except OSError:
                continue  # it's gone
            try:
                if ours(pid):  # still the same one, and from here on it can't become another
                    _signal(fd, signal.SIGKILL)
                    found = True
            except OSError:
                pass
            finally:
                os.close(fd)
        if not found:
            return
        time.sleep(0.05)


def stop(mark, box=None):
    """End what the run with this mark started, or only what one of its tests did."""
    def ours(pid):
        env = _env(pid)
        return bool(mark) and env.get(MARK) == mark and box in (None, env.get(BOX)) and _space(pid) == _space()
    _end(ours)


def stop_gone(parent):
    """End what runs that are gone left running, but nothing in a terminal: somebody may be using it. What only looks
    like theirs is left alone and named. Returns the process ids of those."""
    def ours(pid):
        mark = _env(pid).get(MARK)
        return bool(mark) and _gone(mark) and _space(pid) == _space() and _stat(pid)[4] == '0'
    _end(ours)
    left = {}
    for pid in _others():
        try:
            with open(f'/proc/{pid}/cmdline', 'rb') as f:
                words = os.fsdecode(f.read()).split('\0')
            mark = _env(pid).get(MARK)
            named = set(re.findall(rf'{re.escape(parent)}/{PREFIX}[\w-]+', ' '.join(words)))
            if not all(map(_going, named)) and not (mark and mark.split('.')[2:3] == [_space()] and not _gone(mark)):
                left[pid] = os.path.basename(words[0])
        except OSError:
            pass
    if left:
        print('temproot: left running, because nothing proves that a test started them:',
              ', '.join(f'{name} ({pid})' for pid, name in left.items()), file=sys.stderr)
    return sorted(left)


def sweep(parent, now=None, keep=None):
    """Remove the run folders in `parent` whose run is gone: its process no longer exists, or (where that cannot be
    asked, or the folder does not say) nothing in it changed for a day. Returns the names removed."""
    now, gone = time.time() if now is None else now, []
    stop_gone(parent)
    try:
        names = [n for n in os.listdir(parent) if n.startswith(PREFIX)]
    except OSError:
        return gone
    for n in names:
        p = os.path.join(parent, n)
        try:
            if os.path.realpath(p) == keep or os.path.islink(p) or not os.path.isdir(p):
                continue
            old = now - os.path.getmtime(p) > ORPHAN_AGE
            try:
                with open(os.path.join(p, OWNER), encoding='ascii') as f:
                    pid = int(f.read().strip())
            except (OSError, ValueError):
                pid = None
            # one with an owner goes when the owner is dead; one that never said who owns it, when it is a day old
            # (on Windows, where a process cannot be asked after, age alone decides)
            if ((pid is None or os.name == 'nt') and old) or (pid is not None and not _alive(pid)):
                shutil.rmtree(p, ignore_errors=True)
                gone.append(n)
        except OSError:
            continue
    return gone


def quiet():
    """Give whatever still prints a place without a lock. A test's server leaves its job threads running, and they log
    at the very end, when their folder goes. Python can't take stdout's lock from a thread it has already frozen, so
    now and then it aborted (exit code -6) after every test had passed."""
    for name in ('stdout', 'stderr'):
        was = getattr(sys, name)
        setattr(sys, name, io.StringIO())
        # A thread that looked up the old one just before the swap can still take its lock after this flush. Python
        # only wants that lock again to close the file when it lets go of it, so it's never let go of.
        for f in (was, getattr(was, 'buffer', None)):
            if f is not None:
                ctypes.pythonapi.Py_IncRef(ctypes.py_object(f))
        try:
            was.flush()  # waits for the one printing now
        except (AttributeError, OSError, ValueError):
            pass


def use():
    root = os.environ.get(KEY)
    if root and os.path.isdir(root):  # a program a test started, or this module imported under a second name
        tempfile.tempdir = root
        return root
    root = os.path.realpath(tempfile.mkdtemp(prefix=PREFIX))
    pid, mark = os.getpid(), new_mark()
    try:
        with open(os.path.join(root, OWNER), 'w', encoding='ascii') as f:
            f.write(str(pid))
        sweep(os.path.dirname(root), keep=root)  # what killed runs left behind
    except OSError:
        pass
    for k in (KEY, 'TMPDIR', 'TEMP', 'TMP'):
        os.environ[k] = root
    os.environ[MARK] = mark
    tempfile.tempdir = root

    def remove():
        if os.getpid() == pid:  # not a forked child on its way out
            quiet()
            sys.setswitchinterval(1e-5)  # threads still going would hold up each of the many small reads in stop()
            stop(mark)
            shutil.rmtree(root, ignore_errors=True)

    atexit.register(remove)
    return root


use()
