"""State that survives a power cut.

Every state file is written whole to a temp file beside it and then renamed over the old one, so a reader never
sees half a file. That alone is not enough when the power goes: the rename can reach the disk before the new
file's contents do, and the file comes back as zeros (seen on a Windows machine, November 2026). So the contents
are forced to disk first. Then the old file is whole until the new one is.

Temp files carry the writer's pid, so one left by a process that died is never reused: sweep() removes those.

A file that cannot be read is not an empty one. load() tells the two apart. A file that is not there is `absent`,
and the caller's default is right. One that is empty, cut short, not JSON or of the wrong shape is put aside as
<name>.bad-<time> (the newest three are kept), and the copy put() left beside it (<name>.bak, the file as it was
before its last write) is used instead: `recovered`. With no good copy the store is `broken`: the caller gets its
default, and put() refuses to write over the store until someone who means it saves it again (force=True), so
defaults are never written down as if the user had chosen them.

A file that is there and will not open (no permission, too many open files, another program holding it) is not
damaged. It is read again after a moment, and then the copy is used with the file left exactly as it is. What the
caller holds then came from an older copy or from nothing, so put() refuses, also with force, until load() has read
the file itself (shut). The same while the file is damaged or gone and its copy is there and will not open: that copy
may be the last good one, so the damaged file stays where it is until the copy opens. A store that is read once and then kept in memory is a Memory, which has one rule for this.
"""
import contextlib
import json
import os
import stat
import threading
import time
from pathlib import Path

ORPHAN_AGE = 3600  # a write takes milliseconds: an hour-old temp file has no writer
BAD_KEEP = 3       # copies of a file that could not be read: the newest are kept
READ_RETRY = (0.05, 0.2)  # waits before reading again a file that is there and would not open
SWAP_S = 1.0       # how long a rename is tried again while Windows says another program holds the file
ABSENT, OK, RECOVERED, BROKEN = 'absent', 'ok', 'recovered', 'broken'

_lock = threading.RLock()
_marks = {}      # path -> {'status', 'at', 'kept', 'replaced'}: stores found damaged since this start
_looked = set()  # paths whose folder was searched once for a copy an earlier run put aside
_owed = {}       # path -> the copy a refused save could not put back (_undo)
_here = threading.local()  # .shut: the paths that would not open when this thread last read them


class Broken(OSError):
    """A write to a store that could not be read and has no good copy. An OSError, so a writer that already says
    "could not save" says it for this too."""


class Unsure(Broken):
    """The store could not be saved, and its copy already holds what was refused and could not be put back. What a restart
    would load isn't known, so nobody says that nothing was changed."""


def _parse(raw, shape, check):
    """The JSON in `raw`. ValueError when there is none, or it is not what the store holds."""
    if not raw.strip(b'\x00 \t\r\n'):
        raise ValueError('empty')
    try:
        d = json.loads(raw.decode('utf-8'))
    except RecursionError as exc:
        raise ValueError('nested too deeply') from exc
    if shape is not None and not isinstance(d, shape):
        raise ValueError('wrong type')
    if check is not None and not check(d):
        raise ValueError('not what this file holds')
    return d


def _swap(new, path):
    """os.replace. Windows refuses (access denied, or a sharing violation) for the instant a reader, a virus scanner or a
    backup has either file open, so there it is tried again for up to SWAP_S. Any other error goes up at once."""
    end = time.monotonic() + SWAP_S
    while True:
        try:
            return os.replace(new, path)
        except OSError as e:
            if getattr(e, 'winerror', None) not in (5, 32) or time.monotonic() >= end:
                raise
        time.sleep(0.01)


def _bak(path):
    return path.with_name(path.name + '.bak')


def _bads(path):
    try:
        return sorted(n for n in os.listdir(path.parent) if n.startswith(path.name + '.bad-'))
    except OSError:
        return []


def aside(path):
    """Move a file that cannot be used to <name>.bad-<time>, keeping the newest BAD_KEEP. Its new name, or None
    when there was nothing to move."""
    path = Path(path)
    bad = path.with_name(f'{path.name}.bad-{time.strftime("%Y%m%d-%H%M%S")}')
    try:
        os.replace(path, bad)
    except OSError:
        return None
    for old in _bads(path)[:-BAD_KEEP]:
        try:
            os.unlink(path.with_name(old))
        except OSError:
            pass
    return bad.name


def _mark(path, status, kept):
    _marks[str(path)] = {'status': status, 'at': time.time(), 'kept': kept, 'replaced': False}


def _read(path, waits):
    """The file's bytes. None: it is not there. False: it is there and could not be opened, also after `waits`."""
    for wait in tuple(waits) + (None,):
        try:
            return path.read_bytes()
        except FileNotFoundError:
            return None
        except OSError:
            if wait is None:
                return False
            time.sleep(wait)


def unopened(path):
    """Whether the store is answered from its copy because the file itself would not open."""
    m = _marks.get(str(path))
    return bool(m and m['status'] == RECOVERED and not m['kept'])


def shut(path):
    """Whether the store is there, would not open the last time it was read, and was not put aside: what the caller
    holds is not what is in it."""
    m = _marks.get(str(path))
    return bool(m and not m['kept'] and not m['replaced'] and (os.path.lexists(path) or os.path.lexists(_bak(Path(path)))))


def _shut_error(path):
    return Broken(f"{path.name} is there but can't be opened right now, so nothing was saved. Try again in a moment.")


def _note(key, is_shut):
    """What this thread just read is (not) what the file holds. put() asks: another thread's read that worked says
    nothing about what this one is about to write."""
    here = _here.__dict__.setdefault('shut', set())
    (here.add if is_shut else here.discard)(key)


class Memory:
    """A store that is read once and then kept in memory. take(data, status) puts what was read in place of what the
    memory holds (data is None: nothing was there to read; status is None: a change is taken back).

    While its file would not open, the store is not loaded: the memory is what an older copy says, or nothing, and it
    is only read. Every use and every change asks open() or need() first, under the store's own lock. That tries the
    file again, and once it opens, what it holds is the store and nothing from before is mixed in. So until then
    nothing in the memory may change: a change someone asked for is refused (need, change), and what the server would
    note by itself waits or is dropped.

    Once loaded, the memory is the truth. What the server noted and could not save is saved the next time. A change
    someone asked for that could not be saved is taken back, and said (change)."""

    def __init__(self, path, take, check=None, keep=False, indent=1, bak=True):
        self.path, self.take, self.check, self.keep, self.indent, self.loaded = Path(path), take, check, keep, indent, False
        self.bak = bak      # whether the file from before stays beside it
        self.late = False   # it would not open the first time
        self.dirty = False  # the last save failed: whoever would skip one because nothing is new saves all the same

    def open(self):  # caller holds the store's lock
        """Whether the store is loaded, after one more try when it was not."""
        if not self.loaded:
            d, status = load(self.path, None, dict, self.check, self.keep)
            self.loaded = str(self.path) not in _here.shut
            self.take(d, status)
            self.late = self.late or not self.loaded
        return self.loaded

    def need(self):  # caller holds the store's lock
        """Before a change that someone asked for. Broken when the store is not loaded."""
        if not self.open():
            raise _shut_error(self.path)

    def save(self, obj, fresh=False, force=True):  # caller holds the store's lock
        """Write down what the memory holds (put; the file from before stays beside it)."""
        self.need()
        self.dirty = True
        self.path.parent.mkdir(parents=True, exist_ok=True)
        put(self.path, json.dumps(obj, indent=self.indent), tmp=self.path.with_name(f'{self.path.name}.{os.getpid()}.{threading.get_ident()}.tmp'),
            keep_bak=self.bak, force=force, fresh=fresh, held=True)
        self.dirty = False

    @contextlib.contextmanager
    def change(self, held, fresh=False):  # caller holds the store's lock
        """Around a change that someone asked for. held(): what the memory holds, as it is written. It is saved at the
        end. When that fails, or the change itself does, the memory is again as it was, and the caller hears it."""
        self.need()
        before, dirty = json.dumps(held()), self.dirty
        try:
            yield
            self.save(held(), fresh=fresh)
        except BaseException as e:
            self.take(json.loads(before), None)
            self.dirty = dirty or isinstance(e, Unsure)  # (then the next save writes down what the memory holds)
            if isinstance(e, OSError) and not isinstance(e, Broken):
                raise Broken(f"{self.path.name} couldn't be saved ({e.strerror or type(e).__name__}), so nothing was changed. Try again in a moment.") from e
            raise


def load(path, default, shape=dict, check=None, keep=False):
    """(data, status) for the JSON store at `path`: see the top of this file. shape: the type (or types) its JSON
    is. check(d): whether what was parsed is what the store holds. keep: the .bak is made to match a good file
    on every load, for stores people edit by hand and the server seldom writes."""
    path = Path(path)
    key = str(path)
    raw = _read(path, () if key in _marks else READ_RETRY)
    _note(key, raw is False)
    if raw is False:
        # There, and it will not open. That says nothing about what is in it, so it is not put aside and the copy
        # is not written over it: the copy is only read.
        with _lock:
            try:
                d = _parse(_bak(path).read_bytes(), shape, check)
            except (OSError, ValueError):
                _mark(path, BROKEN, None)
                return default, BROKEN
            _mark(path, RECOVERED, None)
            return d, RECOVERED
    if raw is not None:
        try:
            d = _parse(raw, shape, check)
        except ValueError:
            pass
        else:
            if key in _marks:
                with _lock:
                    m = _marks.get(key)
                    if m and (m['status'] == BROKEN and not m['replaced'] or m['status'] == RECOVERED and not m['kept']):
                        del _marks[key]  # someone put a readable file back, or it opens again and was never damaged
            if keep:
                # After every good load, not only the first: someone who tightened the file by hand and later
                # made a typo gets the tightened file back, not the one from before.
                try:
                    same = _bak(path).read_bytes() == raw
                except OSError:
                    same = False
                if not same:
                    backup(path)
            return d, OK
    if key not in _marks and (raw is not None or _bads(path)):
        _read(_bak(path), READ_RETRY)  # a copy that is busy for a moment gets that moment here, once, and not under the lock
    with _lock:
        if raw is not None and _read(path, ()) != raw:
            return load(path, default, shape, check, keep)  # another thread dealt with it meanwhile
        if raw is None:
            if broken(path) and not shut(path):
                return default, BROKEN
            if key in _looked:
                return default, ABSENT
            bads = _bads(path)
            if not bads:
                _looked.add(key)
                return default, ABSENT
        copy = _read(_bak(path), ())  # (still shut: the next use tries again)
        if copy is False:
            _note(key, True)
            _mark(path, BROKEN, None)
            return default, BROKEN
        _looked.add(key)
        kept = aside(path) if raw is not None else bads[-1]  # put aside by an earlier run, and nobody has dealt with it yet
        try:
            d = _parse(copy or b'', shape, check)
        except ValueError:
            _mark(path, BROKEN, kept)
            return default, BROKEN
        _mark(path, RECOVERED, kept)
        try:
            bak_mode = os.stat(_bak(path)).st_mode & 0o777
        except OSError:
            bak_mode = None
        try:
            put(path, copy, mode=bak_mode)
        except OSError:
            _looked.discard(key)  # still answered from the copy, and the next load tries again
        return d, RECOVERED


def broken(path):
    """Whether the store was found damaged with no good copy, and nobody has saved it again since."""
    m = _marks.get(str(path))
    return bool(m and m['status'] == BROKEN and not m['replaced'])


def status():
    """The stores found damaged since this start, for the apps: [{file, status, at, kept, replaced}]. status is
    `recovered` (read from its last good copy) or `broken` (no good copy: defaults are in use). kept: the name the
    damaged file has now. replaced: a broken store that has been saved again since."""
    with _lock:
        return [dict(m, file=Path(k).name) for k, m in sorted(_marks.items())]


def backup(path, link=False):
    """Keep the file as it is now as <name>.bak, when it holds JSON. False: nothing kept. link: a hard link where
    the disk has them, for put(), which replaces the file right after, so the link keeps the old contents for
    free. Otherwise a copy of its own, which damage to the file itself cannot reach."""
    path = Path(path)
    bak = _bak(path)
    try:
        raw = path.read_bytes()
        _parse(raw, None, None)
    except (OSError, ValueError):
        return False  # nothing good to keep: the copy from before stays
    tmp = bak.with_name(f'{bak.name}.{os.getpid()}.{threading.get_ident()}.tmp')
    try:
        _unlink(tmp)
        try:
            if not link:
                raise OSError('a copy was asked for')
            os.link(path, tmp)
        except OSError:
            _write(tmp, raw, os.stat(path).st_mode & 0o777)
        _swap(tmp, bak)
    except OSError:
        return False
    finally:
        _unlink(tmp)  # rename between two links to the same inode is a no-op
    return True


def _write(path, raw, mode):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, 'O_BINARY', 0), 0o666 if mode is None else mode)
    with os.fdopen(fd, 'wb') as f:
        if mode is not None and os.name != 'nt':
            os.fchmod(f.fileno(), mode)  # also when an older run left the temp file behind
        f.write(raw)
        f.flush()
        os.fsync(f.fileno())


def _unlink(path):
    try:
        os.unlink(path)
    except OSError:
        pass


def _undo(path, old):
    """After a save that failed with its copy in place already: the copy is again of the file as it still is. When that
    will not open, it is what it was: `old`, (bytes, permissions), or None for no copy. False: neither worked."""
    bak = _bak(path)
    if backup(path):
        return True
    new = path.with_name(f'{bak.name}.{os.getpid()}.{threading.get_ident()}.tmp')
    try:
        if old is None:
            os.unlink(bak)
        else:
            _write(new, *old)
            _swap(new, bak)
    except FileNotFoundError:
        return old is None
    except OSError:
        _unlink(new)
        return False
    return True


def _was(bak):
    """(the bytes, the permissions) of a copy, for _undo. None: there is none. False: it will not open."""
    raw = _read(bak, ())
    try:
        return raw if raw is None or raw is False else (raw, os.stat(bak).st_mode & 0o777)
    except OSError:
        return False


def put(path, data, tmp=None, mode=None, keep_bak=False, force=False, fresh=False, held=False):
    """Replace `path` with `data` (text or bytes), durably. tmp: the temp file to use (beside path, unique to the
    writer). mode: the new file's permissions, set before anything is written into it. The temp file is removed
    when the write fails, and the error goes to the caller: nothing was changed then, unless it is Unsure.

    keep_bak: the file as it is now stays beside it as <name>.bak (when it is good), for load() to go back to.
    fresh: the .bak is a copy of the NEW file instead, for a store whose old contents may hold what was just taken
    out of it (a removed machine, a phone's push token). load() must never bring that back.
    force: write even over a store load() found broken. For a save the user asked for, or a store the server
    gathers itself and can gather again. Any other write to a broken store raises Broken. So does every write, force
    or not, while the file is there and would not open: it is whole, and nobody knows what is in it (shut).
    held: the caller read the file itself and has kept it in memory since (Memory), so what others could not read now
    does not matter."""
    path = Path(path)
    if not held and (shut(path) or str(path) in getattr(_here, 'shut', ())):
        _note(str(path), False)  # said once: whoever tries again reads again first
        raise _shut_error(path)
    mark_replaced = False
    if str(path) in _marks and not (held and shut(path)):
        with _lock:
            m = _marks.get(str(path))
            if m and m['status'] == BROKEN and not m['replaced']:
                if not force:
                    raise Broken(f'{path.name} could not be read and has no good copy, so it is not written over')
                mark_replaced = True
    tmp = Path(tmp) if tmp is not None else path.with_name(f'{path.name}.{os.getpid()}.{threading.get_ident()}.tmp')
    raw = data.encode('utf-8') if isinstance(data, str) else data
    bak, copied, retired = _bak(path), False, None
    try:
        _write(tmp, raw, mode)
        with _lock:
            old = _owed.get(str(path), ...)
        owed = old is not ...
        if old is ...:
            old = _was(bak) if fresh else False
        if keep_bak and not fresh and backup(path, link=True):
            with _lock:
                _owed.pop(str(path), None)
            owed = False
        if fresh:
            # The copy gets the new contents first. So at every moment one whole file is there, also when the store
            # itself is missing or was put aside, and at the end what was taken out is in neither.
            new = path.with_name(f'{bak.name}.{os.getpid()}.{threading.get_ident()}.tmp')
            try:
                if old is False:
                    raise OSError('the copy will not open')
                _write(new, raw, mode)
                _swap(new, bak)
                copied = True
            except OSError:
                _unlink(new)
        if (fresh or owed) and not copied:
            # If the backup cannot be updated, retire it before committing a removal.
            # Only do this while the main file still holds a readable copy.
            try:
                if not stat.S_ISREG(bak.lstat().st_mode):
                    raise Broken(f"Check the backup file for {path.name} and try again.")
            except FileNotFoundError:
                pass
            else:
                try:
                    _parse(path.read_bytes(), None, None)
                except ValueError as exc:
                    raise Broken(f"Couldn't update the backup for {path.name}. Check the file and try again.") from exc
                retired = bak.with_name(f'{bak.name}.old.{os.getpid()}.{threading.get_ident()}.tmp')
                _swap(bak, retired)
        try:
            _swap(tmp, path)
        except OSError as e:
            if retired is not None:
                _swap(retired, bak)
            with _lock:
                restore = copied or str(path) in _owed
            if restore:
                if not _undo(path, old):
                    with _lock:
                        _owed[str(path)] = old
                    raise Unsure(f"{path.name} couldn't be saved, and its copy couldn't be put back. After a restart the change may be there or not. Try again in a moment.") from e
                with _lock:
                    _owed.pop(str(path), None)
            raise
        with _lock:
            _owed.pop(str(path), None)
        if retired is not None:
            _unlink(retired)
    except BaseException:
        _unlink(tmp)
        raise
    if mark_replaced:
        with _lock:
            m = _marks.get(str(path))
            if m and m['status'] == BROKEN:
                m['replaced'] = True
    if held and shut(path):
        with _lock:
            _marks.pop(str(path), None)  # it holds what the memory holds


def sweep(folder, now=None, age=ORPHAN_AGE):
    """Remove temp files no writer is coming back for. Returns how many went."""
    now, gone = time.time() if now is None else now, 0
    try:
        names = os.listdir(folder)
    except OSError:
        return 0
    for n in names:
        if not (n.endswith('.tmp') or '.tmp-' in n):
            continue
        p = os.path.join(folder, n)
        try:
            if os.path.isfile(p) and now - os.path.getmtime(p) > age:
                os.unlink(p)
                gone += 1
        except OSError:
            pass
    return gone
