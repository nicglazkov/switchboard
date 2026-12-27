"""The public page is also the feature inventory used in review."""
from pathlib import Path
import unittest


class PlatformTable(unittest.TestCase):
    def test_each_feature_has_five_decisions_and_evidence(self):
        docs = Path(__file__).resolve().parents[1] / 'docs'
        page = docs / 'platforms.md'
        rows = [line for line in page.read_text(encoding='utf-8').splitlines() if line.startswith('|')]
        self.assertIn('| Mac | Windows | Linux | iPhone | Android |', rows[0])
        seen = set()
        for row in rows[2:]:
            cells = [cell.strip() for cell in row.strip('|').split('|')]
            self.assertEqual(len(cells), 8, row)
            feature, *states, check, note = cells
            self.assertTrue(feature and note, row)
            self.assertNotIn(feature, seen)
            seen.add(feature)
            self.assertTrue(set(states) <= {'Done', 'Partial', 'Planned', 'N/A'}, row)
            self.assertIn(check, ('Code', 'Tried'), row)
        self.assertGreaterEqual(len(seen), 64)
