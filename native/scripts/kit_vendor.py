"""Pinned pure Python wheels shared by desktop and standalone home kits."""
import hashlib
import io
import subprocess
import sys
import tarfile
import zipfile
import zlib
from pathlib import Path

WHEELS = {
    '3f/ff/a8d7faaa3573b6e4c775cacbf911a0afbcb4928ce71b3de43119227a396a/zeroconf-0.39.4-py3-none-any.whl':
        ('d60eae9e9c99d1a168ce9ff9de7e7398c23754a0c2004ded230f8d529c5260a0', 'COPYING'),
    '9c/1f/19ebc343cc71a7ffa78f17018535adc5cbdd87afb31d7c34874680148b32/ifaddr-0.2.0-py3-none-any.whl':
        ('085e0305cfe6f16ab12d72e2024030f5d52674afad6911bb1eee207177b8a748', 'LICENSE.txt'),
    'fe/ba/e2081de779ca30d473f21f5b30e0e737c438205440784c7dfc81efc2b029/async_timeout-5.0.1-py3-none-any.whl':
        ('39e3809566ff85354557ec2398b55e096c8364bacac9405a7a1fa429e77fe76c', 'LICENSE'),
}


def check(names, prefix='server-kit/'):
    paths = {'/' + n.lstrip('./') for n in names}
    for url, (_, license_name) in WHEELS.items():
        package, version = Path(url).name.split('-')[:2]
        for tail in (package + '/__init__.py', f'{package}-{version}.dist-info/{license_name}'):
            required = '/' + prefix + 'server/vendor/' + tail
            if not any(n.endswith(required) for n in paths):
                raise SystemExit('Missing kit file ' + required)


def windows(exe):
    # include_bytes! embeds home.tar.gz verbatim. Inspect headers without extracting files.
    pos = -1
    while True:
        pos = exe.find(b'\x1f\x8b\x08', pos + 1)
        if pos < 0:
            raise SystemExit('Missing Windows home kit')
        try:
            stream = io.BytesIO(exe)
            stream.seek(pos)
            with tarfile.open(fileobj=stream, mode='r:gz') as archive:
                names = [m.name.lstrip('./') for m in archive if m.isfile()]
        except (tarfile.TarError, OSError, EOFError, zlib.error):
            continue
        if 'server/server.py' in names:
            check(names, '')
            return names


def fetch(folder, extract):
    for url, (digest, _) in WHEELS.items():
        data = subprocess.check_output(['curl', '-fsSL', '--retry', '2', 'https://files.pythonhosted.org/packages/' + url])
        if hashlib.sha256(data).hexdigest() != digest:
            raise SystemExit('Wrong SHA-256 for ' + Path(url).name)
        if extract:
            with zipfile.ZipFile(io.BytesIO(data)) as wheel:
                wheel.extractall(folder, [n for n in wheel.namelist() if not n.endswith('/RECORD')])
        else:
            (folder / Path(url).name).write_bytes(data)
    if extract:
        check((p.relative_to(folder.parent.parent).as_posix() for p in folder.rglob('*') if p.is_file()), '')


if __name__ == '__main__':
    fetch(Path(sys.argv[1]), '--extract' in sys.argv)
