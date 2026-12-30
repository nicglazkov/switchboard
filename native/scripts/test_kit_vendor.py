import unittest
from unittest.mock import patch
from pathlib import Path
import kit_vendor


class VendorTests(unittest.TestCase):
    def test_wrong_pin(self):
        with patch('subprocess.check_output', return_value=b'bad wheel'), self.assertRaisesRegex(SystemExit, 'SHA-256'):
            kit_vendor.fetch(Path('.'), True)

    def test_missing_package(self):
        with self.assertRaisesRegex(SystemExit, 'zeroconf'):
            kit_vendor.check(['server-kit/server/vendor/ifaddr/__init__.py'])

    def test_missing_download(self):
        with patch('subprocess.check_output', side_effect=OSError), self.assertRaises(OSError):
            kit_vendor.fetch(Path('.'), True)
