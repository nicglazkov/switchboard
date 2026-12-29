"""Offline checks for the simulator audit."""
from pathlib import Path
import runpy
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class PhoneChecks(unittest.TestCase):
    @unittest.skipUnless((ROOT / 'scripts/checks/phone_views.py').is_file(), 'the phone checks are not in this copy')
    def test_everything_peak_needs_a_phone_stack(self):
        check = runpy.run_path(str(ROOT / 'scripts/checks/phone_views.py'))['check_stack']
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            gauge = folder / 'check-Example'
            limit = folder / 'check-Example.limit'
            with self.assertRaises(RuntimeError):
                check(folder, 'Example')
            for peak, size in [(0, 1048576), (601, 1048576), (500, 8388608)]:
                gauge.write_text(str(peak))
                limit.write_text(str(size))
                with self.assertRaises(RuntimeError):
                    check(folder, 'Example')
            gauge.write_text('600')
            limit.write_text('1048576')
            check(folder, 'Example')

    def test_message_rows_keep_their_types(self):
        page = ROOT / 'ios/App/V4/V4ChatPage.swift'
        if not page.exists():
            self.skipTest('Phone sources are private')
        rows = page.read_text().split('private func messages(', 1)[1].split('private func pendingMessage(', 1)[0]
        self.assertNotIn('ScreenPart {', rows)
        self.assertIn('.id(e.id)', rows)

    def test_lazy_message_does_not_index_a_replacement_transcript(self):
        page = ROOT / 'ios/App/V4/V4ChatPage.swift'
        if not page.exists():
            self.skipTest('Phone sources are private')
        row = page.read_text().split('private func message(', 1)[1].split('private func pendingMessage(', 1)[0]
        self.assertNotIn('feed.transcript', row)
