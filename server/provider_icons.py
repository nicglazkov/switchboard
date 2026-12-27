"""Provider icons stored on the home server for the iPhone app.

Files live in `<state_dir>/provider-icons/<name>.png`, where `<name>` matches
`^[a-z0-9]+(-small)?(-dark)?$`. Only plain files (never symlinks) that start
with the PNG signature, are at most 512 x 512 pixels (from the IHDR header),
and are at most 256 KB are listed or served.
"""
import hashlib
import os
import re
import stat
import struct
from pathlib import Path

FOLDER = 'provider-icons'
NAME_RE = re.compile(r'[a-z0-9]+(?:-small)?(?:-dark)?', re.ASCII)
PNG_SIG = b'\x89PNG\r\n\x1a\n'
MAX_BYTES = 256 * 1024
MAX_SIDE = 512


def valid_name(name):
    return isinstance(name, str) and NAME_RE.fullmatch(name) is not None


def png_sides(data):
    """Return (width, height) from a PNG IHDR header, or None if not a usable PNG."""
    if not isinstance(data, (bytes, bytearray)) or len(data) < 24:
        return None
    if data[:8] != PNG_SIG or data[12:16] != b'IHDR':
        return None
    w, h = struct.unpack('>II', data[16:24])
    if not (1 <= w <= MAX_SIDE and 1 <= h <= MAX_SIDE):
        return None
    return (w, h)


def _read_plain_png(path):
    """Read a plain file (not a link) if it is a valid PNG within the size and dimension limits."""
    flags = os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0) | getattr(os, 'O_BINARY', 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        return None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_size > MAX_BYTES:
            os.close(fd)
            return None
        with os.fdopen(fd, 'rb') as f:
            fd = None
            data = f.read(MAX_BYTES + 1)
    except OSError:
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass
        return None
    if len(data) > MAX_BYTES or png_sides(data) is None:
        return None
    return data


def _scan(state_dir):
    """Yield (stem, entry_path) for plain .png files in `<state_dir>/provider-icons`."""
    icons_dir = Path(state_dir) / FOLDER
    try:
        it = os.scandir(icons_dir)
    except OSError:
        return
    with it:
        for entry in it:
            fname = entry.name
            if not fname.endswith('.png'):
                continue
            stem = fname[:-4]
            if not valid_name(stem):
                continue
            try:
                if not entry.is_file(follow_symlinks=False):
                    continue
            except OSError:
                continue
            yield stem, entry.path


def list_icons(state_dir):
    """Return {name: sha256_hex} for every usable icon file, or {} when there is no folder."""
    out = {}
    for stem, path in _scan(state_dir):
        data = _read_plain_png(path)
        if data is not None:
            out[stem] = hashlib.sha256(data).hexdigest()
    return dict(sorted(out.items()))


def read_icon(state_dir, name):
    """Return the PNG bytes for `name` if it is a listed usable icon, else None.

    The path always comes from scanning the folder, never from joining the request's name.
    """
    if not valid_name(name):
        return None
    for stem, path in _scan(state_dir):
        if stem == name:
            return _read_plain_png(path)
    return None
