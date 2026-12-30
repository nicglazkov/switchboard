"""The Windows kit and standalone helper carry the same Mozilla root set."""
from pathlib import Path
import ssl
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


class Roots(unittest.TestCase):
    def test_roots(self):
        sys.path[:0] = [str(ROOT / 'agent'), str(ROOT / 'server')]
        try:
            import releases, selfupdate, sb
        finally:
            del sys.path[:2]
        self.assertEqual(sb._WINDOWS_ROOTS, (ROOT / 'server/cacert.pem').read_text(encoding='utf-8'))
        with patch.object(sys, 'platform', 'win32'), patch.object(releases, '_CTX', None), patch.object(sb, '_TLS', []), \
                patch.object(ssl, 'create_default_context', lambda: ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)):
            for ctx in (releases.context(), selfupdate.tls(), sb.tls_context()):
                self.assertGreater(ctx.cert_store_stats()['x509_ca'], 100)
                self.assertTrue(ctx.check_hostname)
                self.assertEqual(ctx.verify_mode, ssl.CERT_REQUIRED)


if __name__ == '__main__':
    unittest.main()
