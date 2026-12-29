"""Offline contracts for the desktop review. Never starts the picture build."""
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'native/scripts/workspace_review.py'
D = ROOT / 'native/crates/sb-desktop/src'
LAB = ROOT / 'design-lab/workspace-actions'


@unittest.skipUnless(SCRIPT.exists() and (LAB / 'inventory.js').exists(), 'Private review fixtures')
class DesktopReview(unittest.TestCase):
    def test_native_pairs_and_all_settings(self):
        review = runpy.run_path(str(SCRIPT))
        frames = list(review['plan'](('studio/c', 'studio/x'), review['SIZES'], review['THEMES']))
        self.assertEqual(len({row[3] for row in frames}), 720)
        for i in range(0, len(frames), 20):
            page = frames[i:i + 20]
            self.assertEqual(''.join(row[-1] for row in page), 'AAAAABBBBB' * 2)
            self.assertEqual([row[5] for row in page[:5]], [row[5] for row in page[5:10]])
        self.assertEqual(frames[0][4], 'formatted=studio/c')
        self.assertEqual(frames[5][4], 'grid=studio/c')
        self.assertEqual(len({r[4] for r in frames if r[4].startswith('settings=')}), 16)
        with self.assertRaises(ValueError):
            list(review['groups']('not a key', 'studio/x'))

    def test_matched_text_sizes_do_not_overwrite_each_other(self):
        review = runpy.run_path(str(SCRIPT))
        args = (('desk/c', 'desk/x'), ['900x600'], ['harbor-dark'])
        base = list(review['plan'](*args))
        seen = set()
        for scale in (100, 115, 130, 150):
            rows = list(review['plan'](*args, text_size=scale))
            self.assertEqual([r[4:] for r in rows], [r[4:] for r in base])
            names = {r[3] for r in rows}
            self.assertTrue(seen.isdisjoint(names))
            seen.update(names)
        self.assertEqual(len(seen), 240)
        with self.assertRaises(ValueError):
            list(review['plan'](*args, text_size=90))

    def test_full_size_links_and_missing_images(self):
        review = runpy.run_path(str(SCRIPT))
        frames = list(review['plan'](('studio/c', 'studio/x'), ['900x600'], ['graphite-light']))[:20]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            self.assertEqual(len(review['gallery'](path, frames)), 20)
            for row in frames:
                (path / (row[3]+'.png')).write_bytes(b'fixture')
            self.assertFalse(review['gallery'](path, frames))
            page = (path/'index.html').read_text(encoding='utf8')
            self.assertEqual(re.findall('href="([^"]+)"', page), re.findall('src="([^"]+)"', page))
            self.assertEqual(page.count('target="_blank"'), 20)

    def test_action_and_settings_inventory(self):
        data = (LAB / 'inventory.js').read_text(encoding='utf8')
        actions = (D.parent.parent / 'sb-core/src/actions.rs').read_text(encoding='utf8')
        body = actions.split('pub enum ActionId {')[1].split('}')[0]
        for key in re.findall(r'^    (\w+),', body, re.M):
            self.assertIn('["Chatactions","' + key + '"]', data.replace(' ', ''))
        self.assertEqual(data.count('["Settings",'), 16)

    def test_state_labels_and_public_table(self):
        states = json.loads((ROOT / 'scripts/chat_states.json').read_text(encoding='utf8'))
        lanes = (D/'lanes.rs').read_text(encoding='utf8')
        for key in ('need', 'run', 'warm', 'cold', 'idle'):
            self.assertIn('chat_states::' + key.upper(), lanes)
            self.assertIn('**' + states[key][0] + '**', (ROOT/'README.md').read_text(encoding='utf8'))
        self.assertIn('docs/platforms.md', (ROOT/'scripts/public/paths.txt').read_text().splitlines())

    def test_copy_matches_the_actions(self):
        screens = (D.parent.parent / 'sb-install/src/ui/screens.rs').read_text(encoding='utf8')
        self.assertIn('Skip the tour', screens)
        self.assertNotIn('Skip to options', screens)
        self.assertNotIn('with a terminal".into()', (D/'chrome.rs').read_text(encoding='utf8'))
        self.assertIn('Reload flags', (D/'flagsui.rs').read_text(encoding='utf8'))
        self.assertIn('Retry sign-in', (D/'accounts.rs').read_text(encoding='utf8'))
