"""Server routes for provider icons: /api/provider-icons and /api/provider-icon."""
import hashlib
import json
import os
import struct
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
sys.path.insert(0, str(ROOT))

from tests import helpers  # noqa: E402
import fleet as fleet_mod  # noqa: E402
import provider_icons  # noqa: E402
import server  # noqa: E402


def make_png(width=4, height=4, rgba=(220, 40, 40, 255)):
    """Build a minimal valid RGBA PNG in memory (no company icons)."""
    def chunk(tag, body):
        crc = zlib.crc32(tag + body) & 0xFFFFFFFF
        return struct.pack('>I', len(body)) + tag + body + struct.pack('>I', crc)

    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)
    row = b'\x00' + bytes(rgba) * width
    raw = row * height
    return (
        b'\x89PNG\r\n\x1a\n'
        + chunk(b'IHDR', ihdr)
        + chunk(b'IDAT', zlib.compress(raw))
        + chunk(b'IEND', b'')
    )


class ProviderIconsRouteTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.state = Path(self.tmp.name) / 'state'
        self.cfg = Path(self.tmp.name) / 'cfg'
        self.web = Path(self.tmp.name) / 'web'
        self.web.mkdir()
        self.fleet = fleet_mod.Fleet([], transport=lambda *a, **k: {'ok': True})
        self.app = server.App(self.fleet, self.state, self.web, cfg_dir=self.cfg, poll_every=0)
        self.port = helpers.free_port()
        self.httpd = server.make_server('127.0.0.1', self.port, self.app)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self._stop_server)

    def _stop_server(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(5)

    def _get(self, path, host=None):
        req = urllib.request.Request(f'http://127.0.0.1:{self.port}{path}')
        if host is not None:
            req.add_header('Host', host)
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                return resp.status, resp.headers.get('Content-Type', ''), resp.read()
        except urllib.error.HTTPError as e:
            try:
                return e.code, e.headers.get('Content-Type', ''), e.read()
            finally:
                e.close()

    def test_missing_folder_returns_empty_icons_and_404(self):
        code, ctype, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertIn('application/json', ctype)
        self.assertEqual(json.loads(body), {'icons': {}})

        code, _, _ = self._get('/api/provider-icon?name=claude')
        self.assertEqual(code, 404)

    def test_good_files_listed_with_sha256_and_served_as_png(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        base_png = make_png(8, 8, (10, 120, 200, 255))
        dark_png = make_png(8, 8, (240, 240, 240, 255))
        small_dark_png = make_png(4, 4, (50, 200, 90, 255))
        (icons_dir / 'claude.png').write_bytes(base_png)
        (icons_dir / 'codex-dark.png').write_bytes(dark_png)
        (icons_dir / 'antigravity-small-dark.png').write_bytes(small_dark_png)

        code, _, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body), {
            'icons': {
                'antigravity-small-dark': hashlib.sha256(small_dark_png).hexdigest(),
                'claude': hashlib.sha256(base_png).hexdigest(),
                'codex-dark': hashlib.sha256(dark_png).hexdigest(),
            }
        })

        for name, expected in [('claude', base_png), ('codex-dark', dark_png), ('antigravity-small-dark', small_dark_png)]:
            code, ctype, raw = self._get(f'/api/provider-icon?name={name}')
            self.assertEqual(code, 200, name)
            self.assertEqual(ctype, 'image/png', name)
            self.assertEqual(raw, expected, name)

    def test_wrong_names_are_not_listed_and_return_404(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        good = make_png()
        (icons_dir / 'claude.png').write_bytes(good)
        for bad_file in ('Claude.png', 'codex-dark-small.png', 'bad_name.png', 'two-part-name.png', 'claude.svg'):
            (icons_dir / bad_file).write_bytes(good)

        code, _, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertEqual(list(json.loads(body)['icons'].keys()), ['claude'])

        for query in (
            '',
            '?name=',
            '?name=missing',
            '?name=Claude',
            '?name=claude.png',
            '?name=../claude',
            '?name=..%2Fclaude',
            '?name=codex-dark-small',
            '?name=bad_name',
            '?name=claude&name=claude',
            '?name=claude%0A',
        ):
            code, _, _ = self._get(f'/api/provider-icon{query}')
            self.assertEqual(code, 404, query)

    def test_symlinks_are_rejected(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        outside = Path(self.tmp.name) / 'real.png'
        outside.write_bytes(make_png())
        link = icons_dir / 'claude.png'
        try:
            os.symlink(outside, link)
        except OSError:
            self.skipTest('symlinks not permitted here')

        code, _, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body), {'icons': {}})

        code, _, _ = self._get('/api/provider-icon?name=claude')
        self.assertEqual(code, 404)

    def test_too_large_bytes_or_dimensions_are_rejected(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        # Valid 512x512 header (keep small in bytes by forging IHDR dimensions on a tiny PNG).
        tiny = bytearray(make_png(4, 4))
        ok_512 = bytearray(tiny)
        ok_512[16:24] = struct.pack('>II', 512, 512)
        too_wide = bytearray(tiny)
        too_wide[16:24] = struct.pack('>II', 513, 16)
        too_tall = bytearray(tiny)
        too_tall[16:24] = struct.pack('>II', 16, 513)
        zero_side = bytearray(tiny)
        zero_side[16:24] = struct.pack('>II', 0, 16)
        too_big_bytes = bytes(tiny) + b'\x00' * (provider_icons.MAX_BYTES - len(tiny) + 1)

        (icons_dir / 'claude.png').write_bytes(bytes(ok_512))
        (icons_dir / 'codex.png').write_bytes(bytes(too_wide))
        (icons_dir / 'opencode.png').write_bytes(bytes(too_tall))
        (icons_dir / 'copilot.png').write_bytes(bytes(zero_side))
        (icons_dir / 'antigravity.png').write_bytes(too_big_bytes)

        code, _, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertEqual(list(json.loads(body)['icons'].keys()), ['claude'])

        self.assertEqual(self._get('/api/provider-icon?name=claude')[0], 200)
        for bad in ('codex', 'opencode', 'copilot', 'antigravity'):
            self.assertEqual(self._get(f'/api/provider-icon?name={bad}')[0], 404, bad)

    def test_wrong_signature_is_rejected(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        (icons_dir / 'claude.png').write_bytes(b'not a png at all')
        (icons_dir / 'codex.png').write_bytes(b'<svg xmlns="http://www.w3.org/2000/svg"/>')
        (icons_dir / 'opencode.png').write_bytes(b'\x89PNG\r\n\x1a\n' + b'\x00' * 10)  # truncated
        # PNG signature without IHDR chunk
        (icons_dir / 'copilot.png').write_bytes(b'\x89PNG\r\n\x1a\n\x00\x00\x00\x0dXXXX' + b'\x00' * 12)

        code, _, body = self._get('/api/provider-icons')
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body), {'icons': {}})
        for bad in ('claude', 'codex', 'opencode', 'copilot'):
            self.assertEqual(self._get(f'/api/provider-icon?name={bad}')[0], 404, bad)

    def test_access_checks_match_machines_route(self):
        icons_dir = self.state / 'provider-icons'
        icons_dir.mkdir(parents=True)
        (icons_dir / 'claude.png').write_bytes(make_png())

        # A Host header that is not this server's is refused with 403, just like /api/machines.
        self.assertEqual(self._get('/api/machines', host='evil.example:8130')[0], 403)
        self.assertEqual(self._get('/api/provider-icons', host='evil.example:8130')[0], 403)
        self.assertEqual(self._get('/api/provider-icon?name=claude', host='evil.example:8130')[0], 403)


if __name__ == '__main__':
    unittest.main()
