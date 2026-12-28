#!/usr/bin/env python3
"""Check that finished files have nobody's home folder path in them. Run it on every file people download, before
it is signed: a path like that has the username of whoever made the build in it.

    artifact_paths.py FILE_OR_FOLDER...
    artifact_paths.py --show FILE      also print what was found. Only on your own screen, never in a log.
    artifact_paths.py --commit ID FILE_OR_FOLDER...
                                       look for this commit id instead, whole or shortened: a release says nothing
                                       about the private repository it was made in

It looks for /Users/<name>/, /home/<name>/ and C:\\Users\\<name>\\ as plain text and as UTF-16, in the file itself and
inside everything packed in it: ZIP, tar, gzip, bzip2, xz, a Mac disk image, and the app attached to the Windows
installer, however deep. It also looks for account names saved as the owner of the files in a tar.

Names that are nobody's (/Users/you, the build machines of other projects) are in OK_NAMES. A text line with
"leakscan: allow" is skipped, as scripts/public/leakscan.py does. The result says which file has how many, and never
prints the path unless --show is given. Exit status: 0 clean, 1 something was found or a file couldn't be read.
"""
import argparse
from pathlib import Path
import json
import bz2
import gzip
import io
import lzma
import os
import plistlib
import re
import struct
import sys
import tarfile
import zipfile
import zlib

# The examples Switchboard's own texts use, and accounts every computer of a kind has.
OK_NAMES = {'you', 'yourname', 'shared', 'public', 'example', 'foo', 'runner', 'linuxbrew', 'administrator', 'admini~1'}
# Not folders: the helper's own API for the home computer. Rust packs its texts together with nothing between
# them, so the next text can follow straight after ("/home/backup" and then "--undo").
OK_ROUTES = ('status', 'move', 'stay', 'checked', 'backup', 'restore', 'receive', 'commit', 'discard', 'holds', 'left')
# What the Python in the kit has in it, as its makers publish it (python-pins.txt has the checksums).
OK_TEXTS = ('Vinay\\Projects\\simple_launcher\\', 'MyUser\\Common\\.venv', 'd/doe/Mail/letter', 'dt.resources')
# The owners a tar may name.
OK_OWNERS = {'', 'root', 'wheel', 'staff'}

# (one set of characters first: this has to be quick over hundreds of megabytes)
NARROW = re.compile(rb'[/\\](?:home|[Uu][Ss][Ee][Rr][Ss])[/\\]')
WIDE = re.compile(rb'[/\\]\0(?:h\0o\0m\0e\0|[Uu]\0[Ss]\0[Ee]\0[Rr]\0[Ss]\0)[/\\]\0')
# A folder name, up to the next separator or the end of the text it is in. (\\ first: "C:\\\\Users\\\\you" in source)
NAME = re.compile(r'\\?([^/\\:*?"\'`<>|\x00-\x1f\ufffd]{1,64})[/\\\x00"\'`\r\n]')
WINDOW = 80
DEEPEST = 8


class Unreadable(Exception):
    pass


def ok_name(name, after):
    return (name.lower() in OK_NAMES or name.startswith(('$', '%', '{', ' ', '.') + OK_ROUTES)
            or after.startswith(OK_TEXTS))


def own_home():
    """This computer's own home folder. It is looked for as it is, whatever comes after it."""
    home = os.path.expanduser('~').rstrip('/\\')
    parts = re.split(r'[/\\]', home)
    if len(parts) < 3 or parts[-1].lower() in OK_NAMES:
        return []
    return [(home.encode(), 'utf-8'), (home.encode('utf-16le'), 'utf-16le')]


OWN = own_home()


def allowed_line(data, pos):
    start = data.rfind(b'\n', 0, pos) + 1
    end = data.find(b'\n', pos)
    above = data.rfind(b'\n', 0, max(start - 1, 0)) + 1
    return (b'leakscan: allow' in data[start:len(data) if end < 0 else end]
            or b'leakscan: allow next line' in data[above:start])


def home_paths(data):
    """The home folder paths in data, as texts."""
    is_text = b'\0' not in data[:8192]
    out = {}
    for rx, size, code in ((NARROW, 1, 'utf-8'), (WIDE, 2, 'utf-16le')):
        for m in rx.finditer(data):
            folder = m[0].decode(code)
            # (lower case with slashes is Windows' only after a drive, "c:/users/"; else it is some web address)
            if folder not in ('/home/', '/Users/') and not folder.lower() == '\\users\\' and not (
                    folder.lower() == '/users/' and data[m.start() - size:m.start()][:1] == b':'):
                continue
            # (the zero byte: a file that ends right after the name counts too)
            after = data[m.end():m.end() + WINDOW * size].decode(code, 'replace') + '\0'
            n = NAME.match(after)
            if n and not ok_name(n[1], after) and not (is_text and allowed_line(data, m.start())):
                out[m.end()] = folder + after
    for home, code in OWN:
        pos = data.find(home)
        while pos >= 0:
            # (one found above starts at "\Users\" and ends inside this one)
            if not any(pos < p <= pos + len(home) for p in out) and not (is_text and allowed_line(data, pos)):
                out[pos] = data[pos:pos + WINDOW].decode(code, 'replace')
            pos = data.find(home, pos + 1)
    return [out[p] for p in sorted(out)]


def commit_ids(data, commit):
    """Where data has the commit id, whole or its first 7 or more characters, as plain text or UTF-16."""
    out = []
    for code, size in (('ascii', 1), ('utf-16le', 2)):
        start = commit[:7].encode(code)
        pos = data.find(start)
        while pos >= 0:
            after = data[pos:pos + 40 * size].decode(code, 'replace').lower()
            n = 7
            while n < len(commit) and after[n:n + 1] == commit[n]:
                n += 1
            before = data[max(pos - size, 0):pos].decode(code, 'replace')
            # (a short one inside a longer number is chance, for example in a checksum)
            if n >= 12 or not re.match('[0-9a-f]', before) and not re.match('[0-9a-f]', after[n:n + 1]):
                out.append(after[:n])
            pos = data.find(start, pos + 1)
    return out


def setup_files(data):
    """The files attached to the Windows installer (sb-install/src/pack.rs has the layout), or []. The marker is at
    the end, or before the certificate once the file is signed."""
    end = data.rfind(b'SBSETUP!')
    while end >= 8:
        size, = struct.unpack_from('<Q', data, end - 8)
        start = end - 8 - size
        if start >= 0 and data[start:start + 8] == b'SBPACK01':
            break
        end = data.rfind(b'SBSETUP!', 0, end)
    else:
        return []
    count, = struct.unpack_from('<I', data, start + 8)
    at, out = start + 12, []
    for _ in range(count):
        n, = struct.unpack_from('<H', data, at)
        name = data[at + 2:at + 2 + n].decode()
        packed, = struct.unpack_from('<Q', data, at + 2 + n + 8)
        at += 2 + n + 16
        out.append((name, zlib.decompress(data[at:at + packed])))
        at += packed
    return out


def disk_image(data):
    """The whole disk inside a Mac disk image (UDIF: a "koly" block at the end names an XML list of block tables)."""
    end = len(data) - 512
    fork, = struct.unpack_from('>Q', data, end + 24)
    xml, size = struct.unpack_from('>QQ', data, end + 216)
    out = []
    for table in plistlib.loads(data[xml:xml + size])['resource-fork']['blkx']:
        t = table['Data']
        base, = struct.unpack_from('>Q', t, 24)
        for i in range(struct.unpack_from('>I', t, 200)[0]):
            kind, _, _, _, at, n = struct.unpack_from('>IIQQQQ', t, 204 + 40 * i)
            part = data[fork + base + at:fork + base + at + n]
            if kind == 0x80000005:
                out.append(zlib.decompress(part))
            elif kind == 0x80000006:
                out.append(bz2.decompress(part))
            elif kind == 0x80000008:
                out.append(lzma.decompress(part))
            elif kind == 1:
                out.append(part)
            elif kind not in (0, 2, 0x7ffffffe, 0xffffffff):  # nothing stored, a comment, the end
                raise Unreadable('a disk image packed in a way this check does not know')
    return b''.join(out)


def inside(data):
    """[(kind, name, bytes)] of what is packed in data, [] when it is not an archive. The kinds: file, names (of the
    files and links in it) and owner (an account name a tar has)."""
    if data[:4] == b'PK\x03\x04':
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            return ([('names', '', '\n'.join(z.namelist()).encode())]
                    + [('file', e.filename, z.read(e)) for e in z.infolist() if not e.is_dir()])
    if data[:3] == b'\x1f\x8b\x08':
        return [('file', '', gzip.decompress(data))]
    if data[:3] == b'BZh' and data[4:10] == b'1AY&SY':
        return [('file', '', bz2.decompress(data))]
    if data[:6] == b'\xfd7zXZ\0':
        return [('file', '', lzma.decompress(data))]
    if data[257:262] == b'ustar':
        out, names, owners = [], [], set()
        with tarfile.open(fileobj=io.BytesIO(data)) as t:
            for e in t:
                names += [e.name, e.linkname]
                owners |= {e.uname, e.gname}
                if e.isfile():
                    out.append(('file', e.name, t.extractfile(e).read()))
        return (out + [('names', '', '\n'.join(names).encode())]
                + [('owner', '', o.encode()) for o in sorted(owners - OK_OWNERS)])
    if data[-512:-508] == b'koly':
        return [('file', '', disk_image(data))]
    if data[:2] == b'MZ':
        return [('file', n, body) for n, body in setup_files(data)]
    return []


def check(data, where='', depth=0, commit=None):
    """Yields (where, what, [texts]) for each problem in data and in everything packed in it. With commit, the only
    thing looked for is that id."""
    look = (lambda d: commit_ids(d, commit)) if commit else home_paths
    what = 'private commit id' if commit else 'home folder path'
    # (a plain tar holds its files as they are, so they are looked at one by one below)
    hits = [] if data[257:262] == b'ustar' else look(data)
    if hits:
        yield where, what, hits
    try:
        members = inside(data)
        if members and depth >= DEEPEST:
            raise Unreadable('packed too deep')
    except Unreadable as e:
        yield where, f'unreadable: {e}', []
        return
    except Exception as e:  # noqa: BLE001  (its message can have a file name in it, so only its kind is said)
        yield where, f'unreadable: {type(e).__name__}', []
        return
    del data
    while members:
        kind, name, body = members.pop()
        if kind == 'owner':
            if commit:
                continue
            yield where, 'account name as the owner of files', [body.decode()]
        elif kind == 'names':
            hits = look(body)
            if hits:
                yield where, what + ' as a file name', hits
        else:
            yield from check(body, f'{where}/{name}'.strip('/') if name else where, depth + 1, commit)


def files(path):
    if os.path.isdir(path) and not os.path.islink(path):
        for d, dirs, names in os.walk(path):
            dirs.sort()
            for n in sorted(names + [x for x in dirs if os.path.islink(os.path.join(d, x))]):
                p = os.path.join(d, n)
                yield p, os.path.relpath(p, path).replace(os.sep, '/')
    else:
        yield path, ''


def scan(path, commit=None):
    """[(where in it, what, [texts])] for a file or a folder."""
    out = []
    for p, shown in files(path):
        try:
            if os.path.islink(p) and shown:
                data = os.readlink(p).encode()
            else:
                with open(p, 'rb') as f:
                    data = f.read()
        except OSError as e:
            out.append((shown, f'unreadable: {type(e).__name__}', []))
            continue
        out += check(data, shown, commit=commit)
    return out


# None until a limit is set here; each package has its own in limits.json.
DOWNLOAD_BYTES = EXPANDED_BYTES = None


def policy():
    """The size limits. Read only for a finished package: build-device.sh sends this file alone over ssh."""
    return json.loads(Path(__file__).with_name('limits.json').read_text(encoding='utf-8'))['systems']


# Both release commands already pass the final downloads through this gate.
def package_limit(path):
    if not os.path.isfile(path):
        return None if os.path.isdir(path) else 'missing package'
    name, rules = os.path.basename(path).lower(), policy()
    systems = [s for s in rules if '-' + s in name]
    if name.endswith('.dmg'):
        systems = ['mac']
    if name.endswith('.exe'):
        systems = ['windows']
    limits = [rules[s] for s in systems] or list(rules.values())
    download = DOWNLOAD_BYTES or min(p['download_mib'] for p in limits) << 20
    expanded = EXPANDED_BYTES or min(p['expanded_mib'] for p in limits) << 20
    if os.path.getsize(path) > download:
        return f'download exceeds {download} bytes'
    try:
        if str(path).endswith('.zip'):
            with zipfile.ZipFile(path) as archive:
                size = sum(item.file_size for item in archive.infolist())
        elif str(path).endswith(('.tar.gz', '.tgz')):
            with tarfile.open(path, 'r:gz') as archive:
                size = sum(item.size for item in archive if item.isfile())
        else:
            return None
    except (OSError, EOFError, tarfile.TarError, zipfile.BadZipFile):
        return 'could not measure expanded package'
    return f'expanded package exceeds {expanded} bytes' if size > expanded else None


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('paths', nargs='+')
    ap.add_argument('--show', action='store_true', help='print what was found (never in a log)')
    ap.add_argument('--commit', metavar='ID', help='look for this commit id instead of folder paths')
    a = ap.parse_args(argv)
    if a.commit and not re.fullmatch('[0-9a-f]{40}', a.commit):
        ap.error('--commit takes the whole id')
    bad = 0
    for path in a.paths:
        name = os.path.basename(os.path.abspath(path))
        over = package_limit(path)
        if over:
            print(f'package: {name}: {over}. Document a limit change before release.', file=sys.stderr)
            bad += 1
            continue
        found = scan(path, a.commit)
        if not found:
            print(f'paths: {name}: clean')
        for where, what, texts in found:
            bad += 1
            # (a file name inside can be a path itself)
            where = '' if home_paths(where.encode()) else where
            print(f'paths: {name}{": " + where if where else ""}: {f"{len(texts)} x " if texts else ""}{what}')
            for t in sorted(set(texts)) if a.show else []:
                print('    ' + re.split(r'[\x00-\x1f\ufffd]', t)[0])
        sys.stdout.flush()
    if bad:
        print('paths: a build failed its privacy or package check. Nothing may be signed or published until it is clean.',
              file=sys.stderr)
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
