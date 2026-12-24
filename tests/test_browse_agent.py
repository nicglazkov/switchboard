"""History rows say which program a chat runs, so the apps offer a Codex chat only what Codex chats can do."""
import sys, unittest
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet  # noqa: E402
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

    def test_a_time_sent_as_text_breaks_nothing(self):
        """Helpers up to 0.9.22 sent a Codex chat's last_ts as text: History answered 500 for every chat, and the
        cleanup card and "Stop idle chats" failed at each poll."""
        app = self.make()
        row = {'title': 'Codex chat', 'status': 'idle', 'ctx': 5, 'mtime': 100.0, 'active': 100.0, 'kind': 'background',
               'agent': 'codex'}
        self.f.more = [('desk', dict(row, sid=MINE, bg_id='r1', last_ts='1970-01-01T00:03:20.500Z')),
                       ('desk', dict(row, sid=OTHER, bg_id='r2', last_ts='yesterday', child_ts=['x']))]
        app.fleet.poll()
        rows = {r['sid']: r for r in app.feat.browse.query({})['rows']}
        self.assertEqual(rows[MINE]['last'], 200.5)
        self.assertEqual(rows[OTHER]['last'], 100.0)  # not a time at all: the row's other times stand
        app.feat.reaper.decisions()
        app.feat.reaper.decorate(app.fleet.snapshot())

    def test_clean_times(self):
        row = {'last_ts': 5, 'mtime': 1.5, 'archived': None, 'title': 'x'}
        self.assertIs(fleet.clean_times(row), row)
        self.assertEqual(fleet.clean_times({'started': '1970-01-01T01:00:10+01:00', 'last': '1970-01-01T00:00:10'}),
                         {'started': 10.0, 'last': 10.0})


if __name__ == '__main__':
    unittest.main()
