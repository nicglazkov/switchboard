import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import features


class ChatIconsCompat(unittest.TestCase):
    def test_decorate_omits_chat_icon_and_strips_legacy_project_png(self):
        with tempfile.TemporaryDirectory() as tmp:
            saved = Path(tmp) / 'chat-icons.json'
            saved.write_text(json.dumps({'first': '📚'}), encoding='utf-8')
            art_saved = Path(tmp) / 'chat-icons_art.json'
            art_saved.write_text(json.dumps({'first': '89504e470d0a1a0a'}), encoding='utf-8')

            feat = object.__new__(features.Features)
            for attr in ('threads', 'stars', 'reaper', 'auto', 'projects', 'library', 'groups',
                         'budget', 'dispatch', 'later', 'changes', 'master', 'activity',
                         'failover', 'switches'):
                m = mock.MagicMock()
                m.decorate = lambda snap: None
                setattr(feat, attr, m)

            row = {'sid': 'first', 'project_png': '89504e470d0a1a0a', 'chat_icon': '📚'}
            snap = {'machines': [{'sessions': [row], 'replaced': []}]}
            feat.decorate(snap)
            self.assertNotIn('chat_icon', row)
            self.assertNotIn('project_png', row)
            # Saved files on disk are left alone.
            self.assertEqual(json.loads(saved.read_text(encoding='utf-8')), {'first': '📚'})
            self.assertEqual(json.loads(art_saved.read_text(encoding='utf-8')), {'first': '89504e470d0a1a0a'})

    def test_chat_icon_action_is_noop_ok_for_older_apps(self):
        with tempfile.TemporaryDirectory() as tmp:
            saved = Path(tmp) / 'chat-icons.json'
            sid = '11111111-2222-3333-4444-555555555555'
            saved.write_text(json.dumps({sid: '📚'}), encoding='utf-8')
            feat = object.__new__(features.Features)
            feat.app = mock.MagicMock()
            feat.HttpError = RuntimeError
            out = feat.action('studio', 'chat_icon', {'sid': sid, 'emoji': '🧩'})
            self.assertEqual(out, {'ok': True})
            feat.app.bump.assert_not_called()
            self.assertEqual(json.loads(saved.read_text(encoding='utf-8')), {sid: '📚'})
