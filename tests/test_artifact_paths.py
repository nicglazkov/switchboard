"""The check of finished builds for home folder paths (native/scripts/artifact_paths.py), with made-up files."""
import bz2, contextlib, gzip, io, lzma, plistlib, re, struct, subprocess, sys, tarfile, unittest, zipfile, zlib
from pathlib import Path
from shutil import rmtree
from tempfile import mkdtemp

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'native' / 'scripts'))
import artifact_paths as ap  # noqa: E402

BAD = b'\x00\x01/Users/casey/.cargo/registry/src/x.rs\x00'  # leakscan: allow


def zipped(name, body):
    b = io.BytesIO()
    with zipfile.ZipFile(b, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr(name, body)
    return b.getvalue()


def tarred(name, body, owner=''):
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode='w') as t:
        e = tarfile.TarInfo(name)
        e.size, e.uname = len(body), owner
        t.addfile(e, io.BytesIO(body))
    return b.getvalue()


def disk_image(body):
    """A disk image with one zlib block, one plain one and an empty one, as hdiutil lays it out."""
    half = len(body) // 2
    blocks = [zlib.compress(body[:half]), body[half:]]
    table = b'mish' + b'\0' * 196 + struct.pack('>I', 4)
    at = 0
    for kind, part in ((0x80000005, blocks[0]), (1, blocks[1]), (2, b''), (0xffffffff, b'')):
        table += struct.pack('>IIQQQQ', kind, 0, 0, 0, at, len(part))
        at += len(part)
    fork = b''.join(blocks)
    xml = plistlib.dumps({'resource-fork': {'blkx': [{'Data': table}]}})
    koly = bytearray(512)
    koly[:4] = b'koly'
    struct.pack_into('>QQ', koly, 24, 0, len(fork))
    struct.pack_into('>QQ', koly, 216, len(fork), len(xml))
    return fork + xml + bytes(koly)


def setup_exe(name, body, signature=b''):
    """What sb-install/src/pack.rs makes: the installer, the attached file, and after signing a certificate."""
    z = zlib.compress(body)
    pack = b'SBPACK01' + struct.pack('<IH', 1, len(name)) + name + struct.pack('<QQ', len(body), len(z)) + z
    return b'MZ..SBPACK01..SBSETUP!..' + pack + struct.pack('<Q', len(pack)) + b'SBSETUP!' + signature


def what(data):
    return [(w, k) for w, k, _ in ap.check(data)]


class ArtifactPathsTest(unittest.TestCase):
    def test_review_requires_all_evidence_and_matches_exact_bytes(self):
        import json
        import public_review
        root = Path(mkdtemp())
        self.addCleanup(rmtree, root)
        out, review, commit = root / 'out', root / 'review', 'a' * 40
        out.mkdir()
        (out / 'app').write_bytes(b'package')
        for group in ('pictures', 'installer', 'issues', 'jobs'):
            (review / group).mkdir(parents=True)
            (review / group / 'sample').write_bytes(b'clean')
        args = (out, review, commit)
        receipt = json.loads(public_review.verify(*args, prepare=True))
        def save():
            (review / 'review.json').write_text(json.dumps(receipt))
        save()
        with self.assertRaises(ValueError):
            public_review.verify(*args)
        receipt['passed'] = True
        save()
        public_review.verify(*args)
        (out / 'app').write_bytes(b'rebuilt')
        with self.assertRaises(ValueError):
            public_review.verify(*args)
        (review / 'jobs' / 'sample').write_bytes(BAD)
        with self.assertRaises(ValueError):
            public_review.verify(*args, prepare=True)
        (review / 'jobs' / 'sample').unlink()
        with self.assertRaises(ValueError):
            public_review.verify(*args, prepare=True)

    def test_every_system_and_both_text_forms(self):
        for home in ('/Users/casey/', '/home/casey/', 'C:\\Users\\Casey Doe\\', 'c:/users/casey/'):  # leakscan: allow
            for code in ('utf-8', 'utf-16le'):
                data = b'\0' + (home + 'src/a.rs').encode(code) + b'\0\0'
                self.assertEqual(len(ap.home_paths(data)), 1, (home, code))
        self.assertTrue(ap.home_paths(b'\0/home/casey'), 'a path that ends at the name')  # leakscan: allow

    def test_release_size_gate(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        with TemporaryDirectory() as tmp:
            archive = Path(tmp) / 'app.zip'
            archive.write_bytes(zipped('app', b'abc'))
            self.assertIsNone(ap.package_limit(archive))
            with patch.object(ap, 'EXPANDED_BYTES', 2):
                self.assertIn('expanded', ap.package_limit(archive))
            with patch.object(ap, 'DOWNLOAD_BYTES', 1):
                self.assertIn('download', ap.package_limit(archive))

    def test_names_that_are_nobodys_pass(self):
        for ok in (b'/home/holds', b'/home/left', b'/home/stay', b'/Users/you/Claude', b'C:\\Users\\Public\\x', b'/home/linuxbrew/.linuxbrew/bin', b'/home/$USER/x',  # leakscan: allow
                   b'/home/status', b'https://example.com/users/casey/x',
                   b'/home/backup--undo/home/statusThis', b'c:/users//home//users/No key',  # leakscan: allow
                   b'/Users/Shared/switchboard-build/1/release'):
            self.assertEqual(ap.home_paths(b'\0' + ok + b'\0'), [], ok)

    def test_every_copy_of_the_lists_is_the_same(self):
        ps = (ROOT / 'native/scripts/remote/clean-paths.ps1').read_text(encoding='utf-8')
        leak = (ROOT / 'scripts/public/leakscan.py').read_text(encoding='utf-8')
        self.assertEqual(re.findall(r'\(\?!(status\|[a-z|]+)\)', ps), ['|'.join(ap.OK_ROUTES)])
        self.assertEqual(set(re.search(r"\$ok = '(.*)'", ps)[1].split('|')), ap.OK_NAMES)
        self.assertEqual(set(re.findall(r"'(\w+)'", re.search(r'^HOME_ROUTES = \{(.*)\}', leak, re.M)[1])), set(ap.OK_ROUTES))

    def test_a_marked_line_in_a_text_passes_but_not_in_a_program(self):
        line = b"x = '/home/casey/a'  # leakscan: " + b'allow\n'  # leakscan: allow
        self.assertEqual(ap.home_paths(line), [])
        self.assertEqual(len(ap.home_paths(line + b"y = '/home/casey/a'\n")), 1)  # leakscan: allow
        self.assertEqual(len(ap.home_paths(b'\0' + line)), 1)

    def test_archives_however_deep(self):
        for pack in (gzip.compress, bz2.compress, lzma.compress, disk_image, lambda d: zipped('a', d),
                     lambda d: tarred('a', d), lambda d: setup_exe(b'a', d),
                     lambda d: setup_exe(b'a', d, b'\0\0\0certificate')):
            self.assertEqual({k for _, k in what(pack(BAD))}, {'home folder path'})
            self.assertEqual(what(pack(b'nothing here' * 9)), [])
        deep = zipped('app/kit.tgz', gzip.compress(tarred('bin/node', BAD)))
        self.assertEqual(what(deep), [('app/kit.tgz/bin/node', 'home folder path')])

    def test_the_owner_and_the_names_in_a_tar(self):
        self.assertEqual(what(tarred('a', b'ok', owner='casey')), [('', 'account name as the owner of files')])
        self.assertEqual(what(tarred('a', b'ok', owner='root')), [])
        self.assertEqual(what(tarred('./home/casey/a', b'ok')), [('', 'home folder path as a file name')])  # leakscan: allow

    def test_a_broken_archive_is_not_clean(self):
        self.assertEqual([k.split(':')[0] for _, k in what(b'PK\x03\x04broken')], ['unreadable'])
        self.assertEqual([k.split(':')[0] for _, k in what(gzip.compress(b'x' * 99)[:-12])], ['unreadable'])

    def test_what_the_pinned_python_has_in_it_passes(self):
        pdb = b'\0C:\\Users\\Vinay\\Projects\\%s\\dist\\t64.pdb\0'  # leakscan: allow
        self.assertEqual(what(pdb % b'simple_launcher'), [])
        self.assertEqual(len(what(pdb % b'other')), 1)

    def test_the_sources_in_the_server_kit_pass(self):
        # pack-server-kit.sh puts them in the kit, and one example path in a comment would stop every release.
        kit = [ROOT / p for p in ('native/scripts', 'native/crates', 'native/packaging', 'server', 'scripts/install', 'agent')]
        kit = [f for d in kit for f in d.rglob('*') if f.is_file()
               and '__pycache__' not in f.parts and f.suffix not in ('.pyc', '.pyo')]
        with contextlib.redirect_stdout(io.StringIO()) as out:  # not as a command: Windows has no command line this long
            r = ap.main([*map(str, kit)])
        self.assertEqual(r, 0, out.getvalue())

    def test_the_command_fails_and_never_prints_the_path(self):
        d = Path(mkdtemp())
        self.addCleanup(rmtree, d)
        (d / 'app.zip').write_bytes(zipped('Switchboard.exe', BAD))
        (d / 'ok').write_bytes(b'fine')
        run = [sys.executable, ap.__file__]
        r = subprocess.run(run + [str(d / 'app.zip'), str(d / 'ok')], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn('app.zip: Switchboard.exe: 1 x home folder path', r.stdout)
        self.assertIn('ok: clean', r.stdout)
        self.assertNotIn('casey', r.stdout + r.stderr)
        self.assertIn('casey', subprocess.run(run + ['--show', str(d)], capture_output=True, text=True).stdout)
        self.assertEqual(subprocess.run(run + [str(d / 'ok')], capture_output=True).returncode, 0)
        self.assertEqual(subprocess.run(run + [str(d / 'gone')], capture_output=True).returncode, 1)

    def test_a_private_commit_id_is_found_whole_shortened_and_packed(self):
        commit = '3f9c2ab' + '71d4e650' * 4 + 'a'
        for body, found in ((commit.encode(), True), (b'(3f9c2ab)', True), (b'v 3f9c2ab71d4e\n', True), (commit[:9].encode('utf-16le'), True),
                            (b'aa3f9c2ab71' + b'0' * 30, False), (b'3f9c2ac', False), (b'hello', False)):
            for packed in (body, zipped('a', body), gzip.compress(tarred('kit/VERSION', body))):
                self.assertEqual(bool(list(ap.check(packed, commit=commit))), found, body)
        self.assertFalse(list(ap.check(BAD, commit=commit)))
        d = Path(mkdtemp())
        self.addCleanup(rmtree, d)
        (d / 'parts.json').write_text(commit)
        r = subprocess.run([sys.executable, ap.__file__, '--commit', commit, str(d)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn('private commit id', r.stdout)
        self.assertNotIn(commit[:7], r.stdout + r.stderr)
        self.assertEqual(subprocess.run([sys.executable, ap.__file__, '--commit', commit[:7], str(d)], capture_output=True).returncode, 2)


if __name__ == '__main__':
    unittest.main()
