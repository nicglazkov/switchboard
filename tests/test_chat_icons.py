import sys
import tempfile
import unittest
from pathlib import Path
from tests.helpers import fresh_sb

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features


class ChatIcons(unittest.TestCase):
    def test_thread(self):
        with tempfile.TemporaryDirectory() as tmp:
            icons = features.ChatIcons(Path(tmp) / 'icons.json')
            row = {'sid': 'next', 'thread': 'first'}
            snap = {'machines': [{'sessions': [row]}]}
            icons.choose('first', [], '📚')
            icons.decorate(snap)
            self.assertEqual(row['chat_icon'], '📚')
            icons.choose('first', [], '')
            icons.decorate(snap)
            self.assertNotEqual(row['chat_icon'], '📚')

    def test_project_art_follows_the_thread(self):
        with tempfile.TemporaryDirectory() as tmp:
            icons = features.ChatIcons(Path(tmp) / 'icons.json')
            first = {'sid': 'first', 'project_png': '89504e470d0a1a0a'}
            icons.decorate({'machines': [{'sessions': [first]}]})
            second = {'sid': 'next', 'thread': 'first', 'folder': 'notes'}
            icons.decorate({'machines': [{'sessions': [second]}]})
            self.assertEqual(second['chat_icon'], first['chat_icon'])
            self.assertNotIn('project_png', first)

    def test_oversize_and_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            sb = fresh_sb(tmp)
            path = Path(tmp) / 'logo.png'
            path.write_bytes(bytes(9000))
            self.assertIsNone(sb._project_art(tmp))
            path.unlink()
            path.symlink_to(path)
            self.assertIsNone(sb._project_art(tmp))
