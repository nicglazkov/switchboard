"""One temp folder for a whole test run, removed when the run ends.

The tests make a few thousand temp folders a run and most never remove theirs. On a computer where the suite
runs often they pile up in the system's temp folder: one held 109,000 of them after a week, and everything that
lists that folder slowed down, Switchboard's own agent included. So every temp folder a run makes goes inside
one folder of the run's own, and that one is removed at exit. Programs the tests start get it too.

A run that is killed (a timeout, Ctrl-C twice, a cancelled CI job) never reaches its exit, and its folder with
everything in it stayed for good. So each run writes its process id into its folder, and the next run removes
the folders of runs that are no longer there.
"""
import atexit
import ctypes
import io
import os
import shutil
import sys
import tempfile
import time

KEY = 'SB_TESTS_TMP'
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


def sweep(parent, now=None, keep=None):
    """Remove the run folders in `parent` whose run is gone: its process no longer exists, or (where that cannot be
    asked, or the folder does not say) nothing in it changed for a day. Returns the names removed."""
    now, gone = time.time() if now is None else now, []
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
    pid = os.getpid()
    try:
        with open(os.path.join(root, OWNER), 'w', encoding='ascii') as f:
            f.write(str(pid))
        sweep(os.path.dirname(root), keep=root)  # what killed runs left behind
    except OSError:
        pass
    for k in (KEY, 'TMPDIR', 'TEMP', 'TMP'):
        os.environ[k] = root
    tempfile.tempdir = root

    def remove():
        if os.getpid() == pid:  # not a forked child on its way out
            quiet()
            shutil.rmtree(root, ignore_errors=True)

    atexit.register(remove)
    return root


use()
