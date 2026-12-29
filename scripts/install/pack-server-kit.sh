#!/usr/bin/env bash
# Make the server kit: what get-server.sh downloads to install the Switchboard server on a computer with no copy of
# the repository. Run it in a copy of the repository.
#
#   scripts/install/pack-server-kit.sh                                   # into dist/server-kit/
#   scripts/install/pack-server-kit.sh --base https://example.org/sb     # get-server.sh downloads from there
#
# It writes three files:
#   switchboard-server-kit.tar.gz          server/, agent/sb.py, scripts/install/, LICENSE and VERSION, the
#                                          ready-made switchboard-hub and switchboard-node builds in native/dist,
#                                          and the Rust sources, so a computer with Rust can build the hub itself
#   switchboard-server-kit.tar.gz.sha256   its SHA-256, which get-server.sh checks
#   get-server.sh                          the one-line installer; with --base it knows where the kit is
# The kit also carries Switchboard's own Python for every kind of computer (python/python-<kind>.tar.gz, downloaded
# by fetch-python.sh and checked against the SHA-256 pinned in python-pins.txt), so a computer with no Python can
# run the server and the helper. That adds about 135 MB; --python picks fewer kinds, --no-python leaves it out.
# The kit also carries python-zeroconf and what it needs (pure Python wheels, licenses included) in server/vendor, so
# a Linux server without avahi-utils still announces itself; the server uses it only when the computer has none.
# Put all three in one folder on a web server. Then, on the computer that will run the server:
#   curl -fsSL <base>/get-server.sh | bash
#
# Options:
#   --base URL        the folder the three files are served from (bakes <base>/switchboard-server-kit.tar.gz into
#                     get-server.sh; without it, get-server.sh uses the newest public release)
#   --out DIR         where to write them (default dist/server-kit)
#   --no-binaries     leave out the ready-made hub and node builds
#   --no-sources      leave out the Rust sources (native/, as git has it)
#   --no-vendor       leave out server/vendor (python-zeroconf); pip downloads it otherwise
#   --python "KINDS"  carry Python for these kinds only (mac-arm64 mac-x86_64 linux-x86_64 linux-arm64 windows-x86_64)
#   --no-python       carry no Python: every computer then needs its own Python 3.9 or newer
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
OUT="$REPO/dist/server-kit"
BASE="" BINARIES=1 SOURCES=1 VENDOR=1 PYTHON=1 PYTHON_KINDS=""
while [ $# -gt 0 ]; do
  case "$1" in
    --base) BASE="${2:?--base needs a URL}"; shift ;;
    --out) OUT="${2:?--out needs a folder}"; shift ;;
    --no-binaries) BINARIES=0 ;;
    --no-sources) SOURCES=0 ;;
    --no-vendor) VENDOR=0 ;;
    --python) PYTHON_KINDS="${2:?--python needs the kinds, in quotes}"; shift ;;
    --no-python) PYTHON=0 ;;
    -h|--help) sed -n '2,/^set -e/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "pack-server-kit.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
case "$BASE" in ""|http://*|https://*) ;; *) echo "pack-server-kit.sh: --base must start with http:// or https://" >&2; exit 2 ;; esac

# With Developer ID signing set up, refuse an ad hoc Mac node or hub: build-dmg.sh re-signs them, and a kit packed
# before it finishes ships the ad hoc copy. macOS ties privacy grants (Local Network, files) to the signature, so an
# ad hoc node is a new app to it on every update and its grants are lost.
if [ "$BINARIES" = 1 ] && command -v codesign >/dev/null 2>&1; then
  if [ -f "$REPO/native/scripts/hosts.sh" ]; then . "$REPO/native/scripts/hosts.sh"; sb_host_opt SB_SIGN_IDENTITY || true; fi
  if [ -n "${SB_SIGN_IDENTITY:-}" ]; then
    for n in switchboard-node-mac switchboard-hub-mac; do
      p="$REPO/native/dist/$n"
      [ -s "$p" ] || continue
      sig="$(codesign -dv "$p" 2>&1 || true)"  # captured first: grep -q under pipefail can fail on SIGPIPE
      if ! grep -q '^TeamIdentifier=[A-Z0-9]\{10\}$' <<<"$sig"; then
        echo "pack-server-kit.sh: native/dist/$n is not Developer ID signed; run native/scripts/build-dmg.sh first" >&2
        exit 1
      fi
    done
  fi
fi
BASE="${BASE%/}"

# The public half of the update key goes in the kit (server/update.pub): a server checks each update's signature with
# it before it installs it (server/selfupdate.py). It comes from SB_UPDATE_PUBKEY, as it does for the apps.
if [ -f "$REPO/native/scripts/hosts.sh" ]; then . "$REPO/native/scripts/hosts.sh"; sb_host_opt SB_UPDATE_PUBKEY || true; fi
PUBKEY="${SB_UPDATE_PUBKEY:-}"
if [ -n "${SB_UPDATE_PUBKEY_NEXT:-}" ]; then
  [ -n "$PUBKEY" ] || { echo "Set SB_UPDATE_PUBKEY before adding another key" >&2; exit 1; }
  PUBKEY="$PUBKEY
$SB_UPDATE_PUBKEY_NEXT"
fi
if [ -z "$PUBKEY" ]; then
  echo "pack-server-kit.sh: SB_UPDATE_PUBKEY is not set, so servers from this kit can't be updated from the app" >&2
else
  while IFS= read -r key; do
    if ! [[ "$key" =~ ^[A-Za-z0-9+/]{43}=$ ]]; then
      echo "pack-server-kit.sh: expected one public key per line" >&2; exit 1
    fi
  done <<< "$PUBKEY"
fi

[ -f "$REPO/server/server.py" ] && [ -f "$REPO/agent/sb.py" ] || { echo "pack-server-kit.sh: run this in a copy of the repository" >&2; exit 1; }
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$REPO/native/Cargo.toml" 2>/dev/null | head -n 1)
STAMP=$(git -C "$REPO" log -1 --format=%ct 2>/dev/null || date +%s)
# (VERSION has no commit id: a kit is public, and the repository it is made in may not be)
# What these files are, so a server can tell when its files are not all this version's (serverctl.py).
CODE=$(python3 -B "$REPO/server/serverctl.py" codeprint "$REPO")
[ -n "$CODE" ] || { echo "pack-server-kit.sh: the server's files could not be read" >&2; exit 1; }
mkdir -p "$OUT"
KIT="$OUT/switchboard-server-kit.tar.gz"

# python-zeroconf 0.39.4 is the last release with a pure Python wheel; it runs on Python 3.7 and later.
WHEELS="" PYDIR=""
cleanup() { [ -z "$WHEELS" ] || rm -rf "$WHEELS"; [ -z "$PYDIR" ] || rm -rf "$PYDIR"; }
trap cleanup EXIT
# Switchboard's own Python. A download that fails or does not match its pin stops the pack: a kit that silently
# lacks it would install only where Python already is.
if [ "$PYTHON" = 1 ]; then
  PYDIR=$(mktemp -d)
  # shellcheck disable=SC2086  # the kinds are separate words
  bash "$HERE/fetch-python.sh" "$PYDIR" $PYTHON_KINDS >&2 || {
    echo "pack-server-kit.sh: Python was not added, so no kit was made. Fix the download, or pass --no-python for a kit that uses each computer's own Python." >&2
    exit 1
  }
fi
if [ "$VENDOR" = 1 ]; then
  WHEELS=$(mktemp -d)
  if ! python3 -m pip download -q --no-deps --only-binary=:all: --platform any --python-version 3.9 -d "$WHEELS" \
      zeroconf==0.39.4 ifaddr==0.2.0 async-timeout==5.0.1 >/dev/null 2>&1; then
    echo "pack-server-kit.sh: could not download python-zeroconf (offline?); the kit is made without server/vendor" >&2
    rm -rf "$WHEELS"
    WHEELS=""
  fi
fi

# Python's tarfile makes the same archive on macOS and Linux: sorted names, one time stamp, no owners.
python3 - "$REPO" "$KIT" "${VERSION:-unknown}" "$STAMP" "$BINARIES" "$SOURCES" "$WHEELS" "$PYDIR" "$CODE" "$PUBKEY" <<'PY'
import contextlib, glob, gzip, io, os, subprocess, sys, tarfile, tempfile, zipfile
repo, out, version, stamp = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
binaries, sources, wheels, pydir = sys.argv[5] == '1', sys.argv[6] == '1', sys.argv[7], sys.argv[8]
code, pubkey = sys.argv[9], sys.argv[10]
top = 'switchboard-server-kit'
skip_dirs = {'__pycache__', '.pytest_cache', '.mypy_cache', '.ruff_cache', '.venv'}
files = []
for base in ('server', 'scripts/install'):
    for d, dirs, names in os.walk(os.path.join(repo, base)):
        # Only the pinned wheels below populate server/vendor, even on a reused checkout.
        if d == os.path.join(repo, 'server') and 'vendor' in dirs:
            dirs.remove('vendor')
        dirs[:] = sorted(x for x in dirs if x not in skip_dirs)
        files += [os.path.join(d, n) for n in names if not n.endswith(('.pyc', '.pyo')) and n != '.DS_Store']
files += [os.path.join(repo, 'agent', 'sb.py'), os.path.join(repo, 'LICENSE'),
          os.path.join(repo, 'native', 'crates', 'sb-core', 'src', 'term', 'schemes.json')]
kept = []
if binaries:
    for n in ('switchboard-hub-linux', 'switchboard-hub-mac', 'switchboard-hub.exe', 'switchboard-node-linux',
              'switchboard-node-mac', 'switchboard-node.exe'):
        p = os.path.join(repo, 'native', 'dist', n)
        if os.path.isfile(p) and os.path.getsize(p):
            files.append(p); kept.append(n)
if sources:
    try:
        tracked = subprocess.run(['git', '-C', repo, 'ls-files', '-z', 'native', 'branding.toml'], capture_output=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        sys.exit('pack-server-kit.sh: the Rust sources are read from git; this is not a git checkout (try --no-sources)')
    # In the private repository: a kit is public, so what the public copy leaves out (scripts/public/paths.txt) stays out.
    private = ('native/dist/', 'native/target/')
    rules = os.path.join(repo, 'scripts', 'public', 'paths.txt')
    if os.path.isfile(rules):
        with open(rules, encoding='utf-8') as f:
            private += tuple(l.strip()[1:] for l in f if l.startswith('!native/'))
    files += [os.path.join(repo, n) for n in tracked.decode().split('\0')
              if n and not n.startswith(private) and '/screenshots/' not in n]
files = sorted(set(f for f in files if os.path.isfile(f)))

def add(tar, name, data, mode):
    info = tarfile.TarInfo(f'{top}/{name}')
    if isinstance(data, bytes):
        info.size, data = len(data), io.BytesIO(data)
    else:
        info.size = os.fstat(data.fileno()).st_size
    info.mtime, info.mode = stamp, mode
    info.uid = info.gid = 0
    info.uname = info.gname = ''
    tar.addfile(info, data)

@contextlib.contextmanager
def archive():
    # Stream the kit, including the Python builds. A late read or compression
    # failure must not leave a partial file at the download path.
    with tempfile.TemporaryDirectory(dir=os.path.dirname(out)) as tmp:
        path = os.path.join(tmp, 'kit')
        with open(path, 'wb') as fh, gzip.GzipFile(filename='', mode='wb', fileobj=fh, mtime=stamp) as gz:
            with tarfile.open(fileobj=gz, mode='w|', format=tarfile.PAX_FORMAT) as tar:
                yield tar
        os.replace(path, out)

with archive() as tar:
    add(tar, 'VERSION', f'{version}\ncode {code}\n'.encode(), 0o644)
    for f in files:
        rel = os.path.relpath(f, repo)
        mode = 0o755 if os.access(f, os.X_OK) or rel.startswith('native/dist/') and not rel.endswith('.exe') else 0o644
        with open(f, 'rb') as fh:
            add(tar, rel, fh, mode)
    if pubkey:
        add(tar, 'server/update.pub', (pubkey + '\n').encode(), 0o644)
    pythons = []
    for n in sorted(os.listdir(pydir)) if pydir else []:  # as fetch-python.sh left them: archives, SHA256SUMS, VERSION
        with open(os.path.join(pydir, n), 'rb') as fh:
            add(tar, f'python/{n}', fh, 0o644)
        if n.endswith('.tar.gz'):
            pythons.append(n[len('python-'):-len('.tar.gz')])
    vendored = []
    for whl in sorted(glob.glob(os.path.join(wheels, '*.whl'))) if wheels else []:
        with zipfile.ZipFile(whl) as z:
            for n in sorted(z.namelist()):
                if not n.endswith('/') and not n.endswith(('.pyc', '.pyo', '/RECORD')):
                    add(tar, f'server/vendor/{n}', z.read(n), 0o644)
        vendored.append(os.path.basename(whl).split('-')[0])
print(f'{len(files) + 1} files; ready-made builds: {", ".join(kept) or "none"}; Rust sources: {"yes" if sources else "no"}; '
      f'vendored: {", ".join(vendored) or "none"}; Python: {", ".join(pythons) or "none"}')
PY

# Nobody's home folder path goes out with a kit: the ready-made builds can have the build computer's in them.
python3 "$REPO/native/scripts/artifact_paths.py" "$KIT" >&2 || {
  rm -f "$KIT"
  echo "pack-server-kit.sh: no kit was made. Build the hub and node again with native/scripts/build-*.sh, or pass --no-binaries." >&2
  exit 1
}

( cd "$OUT" && if command -v sha256sum >/dev/null; then sha256sum switchboard-server-kit.tar.gz; else shasum -a 256 switchboard-server-kit.tar.gz; fi ) >"$KIT.sha256"
if [ -n "$BASE" ]; then
  sed "s|^KIT_DEFAULT=\".*\"|KIT_DEFAULT=\"$BASE/switchboard-server-kit.tar.gz\"|" "$HERE/get-server.sh" >"$OUT/get-server.sh"
else
  cp "$HERE/get-server.sh" "$OUT/get-server.sh"
fi
chmod 755 "$OUT/get-server.sh"

echo "Server kit ${VERSION:-} in $OUT"
echo "  $(cut -d ' ' -f 1 <"$KIT.sha256")  switchboard-server-kit.tar.gz ($(($(wc -c <"$KIT") / 1024)) KB)"
if [ -n "$BASE" ]; then
  echo "Serve that folder at $BASE, then on the new server computer:"
  echo "  curl -fsSL $BASE/get-server.sh | bash"
else
  echo "No --base given, so get-server.sh downloads the kit from the newest public release. For this kit:"
  echo "  curl -fsSL <base>/get-server.sh | SWITCHBOARD_KIT_URL=<base>/switchboard-server-kit.tar.gz bash"
fi
