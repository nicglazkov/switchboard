"""Keeps the logs of the server, the hub and the downloads from growing forever, where they are plain files (a Mac,
Windows, and Linux without systemd; the journal looks after its own size).

A log past MAX_BYTES moves to <name>.log.1, .1 to .2 and so on, and KEEP old ones stay.

- On a Mac and without systemd the service manager or the shell holds each log open for as long as the part runs, so a
  log can't be renamed: its text is copied out and the file is emptied in place. The server does that for all three
  (keep). They are open for appending, so the next line lands at the new end. A line written in the moment between
  the copy and the emptying is lost (switch).
- On Windows cmd.exe holds the file and would write on at the old place. So each part's output goes through a pipe to
  this file, run as a program, which is the only one that writes the log:
      server.py 2>&1 | python logfile.py server.log
  When that program ends before its part does, the part writes the log itself (Output; the hub has its own).

Standard library only."""
import os, shutil, sys, threading, time
from pathlib import Path

MAX_BYTES = 4 << 20
KEEP = 3
EVERY = 30  # seconds between two looks at the sizes
PARTS = ('server', 'hub', 'downloads')
PATH_KEY = 'SWITCHBOARD_LOG'  # the log a part's pipe leads to; set only where there is a pipe


def old(path, n):
    path = Path(path)
    return path.with_name(f'{path.name}.{n}')


def switch(path, limit=None):
    """Moves a log's text to <path>.1 and empties the log. Of one that grew far past the limit (from before this was
    here) only the end is kept. OSError when it can't: the log is then as it was."""
    path, limit = Path(path), limit or MAX_BYTES
    tmp, reserve = old(path, 'new'), old(path, 'reserve')
    moved, emptied = [], False

    def move(a, b):
        os.replace(a, b)
        moved.append((a, b))

    try:
        with open(path, 'r+b') as src, open(tmp, 'wb') as out:
            size = src.seek(0, 2)
            start = max(0, size - limit * 2)
            if start:
                src.seek(start - 1)
                src.readline(limit * 2 + 1)
                if src.tell() >= size:  # one very long line
                    src.seek(start)
            else:
                src.seek(0)
            out.write(src.read(limit * 2))
            shutil.copymode(path, tmp)
            out.close()
            if old(path, KEEP).exists():
                move(old(path, KEEP), reserve)
            for n in range(KEEP, 1, -1):
                if old(path, n - 1).exists():
                    move(old(path, n - 1), old(path, n))
            with open(tmp, 'ab') as out:
                out.write(src.read(limit))  # what was written meanwhile
            move(tmp, old(path, 1))
            with open(old(path, 1), 'ab') as out:
                for _ in range(4):
                    rest = src.read(limit)
                    if not rest:
                        break
                    out.write(rest)
                    out.flush()
                else:
                    return  # retry rotation later without truncating unread data
                # A line written right here, after the read that found nothing more, is lost. No file can be read and
                # emptied in one step, so any log that's copied and emptied has this gap. Nothing may come between.
                src.truncate(0)
                emptied = True
    finally:
        if not emptied:
            # Undo only successful moves, including publication of the new copy.
            for a, b in reversed(moved):
                os.replace(b, a)
        for scratch in (tmp, reserve if emptied else None):
            if scratch is not None:
                try:
                    scratch.unlink()
                except OSError:
                    pass


def appends_to(path, fd=1):
    """Whether `fd` (this program's output) is that very file, open for appending. Only then is it safe to empty."""
    try:
        import fcntl
        a, b = os.fstat(fd), os.stat(path)
        return (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino) and bool(fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_APPEND)
    except (ImportError, OSError):
        return False


def trim(folder, limit=None):
    """Switches each part's log in `folder` that is past the limit."""
    for p in PARTS:
        f = Path(folder) / f'{p}.log'
        try:
            if f.stat().st_size > (limit or MAX_BYTES):
                switch(f, limit)
        except OSError:
            pass  # not there, or no room: the next look tries again


def tail(path, lines, most=400_000):
    """The newest `lines` lines, reaching into <path>.1 when the log was switched a moment ago. OSError when there is
    no log."""
    def end(p):
        with open(p, 'rb') as f:
            f.seek(max(0, f.seek(0, 2) - most))
            return f.read().decode('utf-8', 'replace').splitlines()
    if lines <= 0:
        return []
    out = end(path)
    if len(out) < lines:
        try:
            out = end(old(path, 1)) + out
        except OSError:
            pass
    return out[-lines:]


class Repeats:
    """Writes a message that comes again and again once, then how often it came: at most one line a minute."""

    def __init__(self, write, every=60, clock=time.monotonic):
        self.write, self.every, self.clock = write, every, clock
        self.last, self.more, self.since, self.lock = None, 0, 0.0, threading.Lock()

    def _said(self):
        if self.more:
            self.write(f'(the same again, {self.more} more time{"" if self.more == 1 else "s"})')
        self.more, self.since = 0, self.clock()

    def __call__(self, msg):
        with self.lock:
            if msg == self.last:
                self.more += 1
                if self.clock() - self.since >= self.every:
                    self._said()
                return
            self._said()
            self.last = msg
            self.write(msg)

    def tick(self):
        """Says a count that has waited long enough, for a message that stopped coming."""
        with self.lock:
            if self.more and self.clock() - self.since >= self.every:
                self._said()


class Output:
    """This program's stdout or stderr, where a line that can't be written never stops whoever wrote it. When the
    program at the other end of the pipe is gone, both go straight to the log (`path`) from then on."""
    lock, own, looked = threading.RLock(), False, 0.0

    def __init__(self, stream, path=None):
        self.stream, self.path = stream, path

    def __getattr__(self, name):
        return getattr(self.stream, name)

    def _try(self, what, *args):
        with Output.lock:
            for _ in range(2):
                try:
                    what(*args)
                    break
                except (OSError, ValueError):
                    if not self._take_over():
                        break
            if Output.own and time.monotonic() - Output.looked >= EVERY:
                Output.looked = time.monotonic()
                try:
                    if os.path.getsize(self.path) > MAX_BYTES:
                        switch(self.path)
                except OSError:
                    pass

    def _take_over(self):
        if not self.path or Output.own:
            return False
        try:
            fd = os.open(self.path, os.O_WRONLY | os.O_APPEND | os.O_CREAT | getattr(os, 'O_BINARY', 0), 0o644)
        except OSError:
            return False  # the next line tries again
        try:
            os.dup2(fd, 1)
            os.dup2(fd, 2)
            Output.own = True
            os.write(fd, b'(the program that wrote this log has ended, so this part writes it itself now)\n')
        except OSError:
            pass
        finally:
            os.close(fd)
        return Output.own

    def write(self, text):
        self._try(self.stream.write, text)
        return len(text)

    def writelines(self, lines):
        for line in lines:
            self.write(line)

    def flush(self):
        self._try(self.stream.flush)


def safe_output():
    """For a part's main program, before it writes anything."""
    path = os.environ.get(PATH_KEY) or None
    if sys.stdout is not None:
        sys.stdout = Output(sys.stdout, path)
    if sys.stderr is not None:
        sys.stderr = Output(sys.stderr, path)


def keep(folder, repeats=None, every=EVERY):
    """The server's own thread for all of this. `folder` is where the logs are, or None when they aren't files."""
    mine = Path(folder) / 'server.log' if folder else None

    def run():
        while True:
            time.sleep(every)
            if repeats:
                repeats.tick()
            if mine and appends_to(mine):
                trim(folder)
    threading.Thread(target=run, daemon=True).start()


def pipe(path, src, limit=None):
    """Writes everything from `src` to the log until it ends, switching the log between two lines. It never gives up
    on an error: the part at the other end of the pipe would stop with it."""
    path, limit, f, size, wait = Path(path), limit or MAX_BYTES, None, 0, 0.0
    while True:
        try:
            data = os.read(src, 65536)
        except InterruptedError:
            continue
        if not data:
            break
        while data:
            line, nl, rest = data.partition(b'\n') if size + len(data) > limit else (data, b'', b'')
            try:
                if f is None:
                    f = open(path, 'ab', buffering=0)
                    size = f.seek(0, 2)
                f.write(line + nl)
                size += len(line) + len(nl)
                if size > limit and (nl or size >= 2 * limit) and time.monotonic() >= wait:
                    f.close()
                    f = None
                    wait = time.monotonic() + EVERY  # one that can't be switched is not tried again at every line
                    switch(path, limit)
                    wait = 0.0
            except OSError:
                pass  # a full disk, or a log somebody else holds: this text is lost, the next is tried again
            data = rest
    if f:
        f.close()


if __name__ == '__main__':
    pipe(sys.argv[1], sys.stdin.fileno())
