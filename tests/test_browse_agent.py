"""History rows say which program a chat runs, so the apps offer a Codex chat only what Codex chats can do."""
import sys, unittest
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
from tests import test_sent  # noqa: E402
from tests.test_sent import MINE, OTHER  # noqa: E402


class BrowseAgent(unittest.TestCase):
    make = test_sent.Sent.make

    def test_a_codex_row_carries_its_agent(self):
        app = self.make()
        self.f.more = [('desk', {'sid': MINE, 'title': 'Codex chat', 'status': 'idle', 'ctx': 5, 'mtime': self.now[0],
                                 'kind': 'interactive', 'agent': 'codex'}),
                       ('desk', {'sid': OTHER, 'title': 'Claude chat', 'status': 'idle', 'ctx': 5, 'mtime': self.now[0],
                                 'kind': 'interactive'})]
        app.fleet.poll()
        rows = {r['sid']: r for r in app.feat.browse.query({})['rows']}
        self.assertEqual(rows[MINE].get('agent'), 'codex')
        self.assertNotIn('agent', rows[OTHER])


if __name__ == '__main__':
    unittest.main()
