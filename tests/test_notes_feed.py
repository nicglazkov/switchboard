"""The daily look for newer model notes (server/notesfeed.py): what is asked, what is taken, and what is kept. No test
here goes to the internet: every answer is made up."""
import copy, io, json, os, sys, tempfile, unittest, urllib.error
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import models, notesfeed, releases  # noqa: E402

NOW = 1_800_000_000  # 2027-01-15T08:00:00Z
NOTE = {'summary': 'A model.', 'strengths': ['One', 'Two'], 'weaknesses': ['Three', 'Four'], 'checked': '2027-01-14',
        'sources': [{'url': 'https://example.com/a', 'for': ['s1', 's2', 'w1', 'w2']}]}
YOUNG = {'summary': models.TOO_NEW, 'strengths': [], 'weaknesses': [], 'checked': '2027-01-14', 'since': '2027-01-14',
         'sources': [{'url': 'https://example.com/a', 'for': []}]}


def notes(updated='2027-01-14T00:00:00Z', **models_):
    return {'updated': updated, 'models': {k.replace('_', '-'): v for k, v in models_.items()} or {'new-1': NOTE}}


class Net:
    """Stands in for the web: what it was asked, and what it says."""
    def __init__(self, says):
        self.says, self.asked = says, []

    def __call__(self, req, timeout):
        self.asked.append((req, timeout))
        if isinstance(self.says, Exception):
            raise self.says
        return io.BytesIO(self.says if isinstance(self.says, bytes) else json.dumps(self.says).encode())


class FeedTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir, self.now, self.on = Path(t.name), NOW, True
        for p in (mock.patch.object(models, 'NOTES', models.NOTES), mock.patch.dict(os.environ, {'SWITCHBOARD_RELEASES': 'acme/board'}),
                  mock.patch.object(notesfeed, 'REPO', 'acme/notes'), mock.patch.object(notesfeed, 'SHIPPED', self.dir / 'shipped.json')):
            p.start()
            self.addCleanup(p.stop)

    def feed(self, says):
        self.net = Net(says)
        f = notesfeed.Feed(self.dir, on=lambda: self.on, opener=self.net, clock=lambda: self.now, log=lambda s: None)
        f.start_from_disk()
        return f

    def test_a_newer_file_is_used_and_kept(self):
        f = self.feed(notes())
        f.tick()
        self.assertEqual(list(models.NOTES), ['new-1'])
        with mock.patch.object(models, 'NOTES', {}):  # after a restart, with nothing to reach
            self.feed(urllib.error.URLError('off'))
            self.assertEqual(list(models.NOTES), ['new-1'])

    def test_the_request_says_nothing_about_anyone(self):
        self.feed(notes()).tick()
        (req, timeout), = self.net.asked
        self.assertEqual(req.full_url, 'https://raw.githubusercontent.com/acme/notes/model-notes/v1/model_notes.json')
        self.assertEqual((req.get_method(), req.data, req.header_items()), ('GET', None, [('User-agent', 'Switchboard-server')]))
        self.assertLessEqual(timeout, 10)

    def test_without_an_address_nothing_is_asked(self):
        f = self.feed(notes())
        with mock.patch.object(notesfeed, 'REPO', None):
            f.tick()
        self.assertEqual((notesfeed.address() is None, self.net.asked), (False, []))

    def test_once_a_day_also_over_restarts(self):
        self.feed(notes()).tick()
        for later, asks in ((3600, 0), (86399, 0), (86400, 1)):
            self.now = NOW + later
            f = self.feed(notes())
            f.tick()
            f.tick()
            self.assertEqual(len(self.net.asked), asks, later)

    def test_no_answer_keeps_what_there_is_and_asks_again_in_an_hour(self):
        self.feed(notes()).tick()
        self.now += 86400
        f = self.feed(urllib.error.URLError('off'))
        f.tick()
        self.now += 600
        f.tick()
        self.assertEqual(len(self.net.asked), 1)
        self.now += 3600
        f.tick()
        self.assertEqual((len(self.net.asked), list(models.NOTES)), (2, ['new-1']))

    def test_a_file_that_is_not_there_waits_a_day(self):
        f = self.feed(urllib.error.HTTPError('u', 404, 'no', {}, None))
        f.tick()
        self.now += 7200
        f.tick()
        self.assertEqual(len(self.net.asked), 1)

    def test_never_an_older_file(self):
        self.feed(notes('2027-01-14T00:00:00Z')).tick()
        self.now += 86400
        self.feed(notes('2027-01-13T00:00:00Z', old_1=NOTE)).tick()
        self.assertEqual(list(models.NOTES), ['new-1'])

    def ship(self, updated, held=None, **models_):
        (self.dir / 'shipped.json').write_text(json.dumps(dict(notes(updated, **models_), held=held or {})))

    def test_each_note_is_the_newer_one_of_fetched_and_shipped(self):
        self.ship('2027-01-10T00:00:00Z', a_1=dict(NOTE, summary='Shipped.', checked='2027-01-10'), b_1=dict(NOTE, summary='Shipped.', checked='2027-01-01'), c_1=NOTE)
        self.feed(notes(a_1=dict(NOTE, checked='2027-01-02'), b_1=dict(NOTE, checked='2027-01-02'), d_1=NOTE)).tick()
        self.assertEqual({k: n['summary'] for k, n in models.NOTES.items()}, {'a-1': 'Shipped.', 'b-1': 'A model.', 'c-1': 'A model.', 'd-1': 'A model.'})

    def test_taken_back_stays_away_after_an_update_too(self):
        self.ship('2027-01-01T00:00:00Z', a_1=NOTE, b_1=dict(NOTE, summary='Bad.', checked='2027-01-05'))
        back = dict(notes(a_1=NOTE, b_1=dict(NOTE, checked='2027-01-02')), held={'a-1': '2027-01-14', 'b-1': '2027-01-14'})
        del back['models']['a-1']
        self.feed(back).tick()
        want = {'b-1': 'A model.'}
        self.assertEqual({k: n['summary'] for k, n in models.NOTES.items()}, want)
        # a newer Switchboard, made without knowing
        self.ship('2027-01-15T00:00:00Z', a_1=NOTE, b_1=dict(NOTE, summary='Bad.', checked='2027-01-05'))
        self.feed(urllib.error.URLError('off'))
        self.assertEqual({k: n['summary'] for k, n in models.NOTES.items()}, want)
        # until somebody checked it again
        self.ship('2027-01-15T00:00:00Z', a_1=dict(NOTE, summary='Better.', checked='2027-01-15'))
        self.feed(urllib.error.URLError('off'))
        self.assertEqual({k: n['summary'] for k, n in models.NOTES.items()}, {'a-1': 'Better.', **want})

    def test_a_file_with_anything_wrong_is_refused_whole(self):
        shipped = models.NOTES
        bad = [b'', b'{', b'[]', b'null', b'\xff\xfe', b'[' * 100000, {'models': {'new-1': NOTE}}, notes(updated=5), notes(updated='yesterday'),
               notes(updated='2027-13-45T99:00:00Z'), notes(updated='2027-01-20T00:00:00Z'), {'updated': '2027-01-14T00:00:00Z', 'models': {}},
               {'updated': '2027-01-14T00:00:00Z', 'models': []}, notes(new_1=NOTE, new_2=dict(NOTE, summary='<b>x</b>')),
               json.dumps(notes()).encode() + b' ' * notesfeed.MAX_BYTES]
        for says in bad:
            with tempfile.TemporaryDirectory() as d:
                self.dir = Path(d)
                self.feed(says).tick()
                self.assertIs(models.NOTES, shipped, str(says)[:80])

    def test_an_answer_that_never_ends_is_given_up(self):
        t = [0.0]

        class Slow(io.BytesIO):
            def read1(self, n=-1):
                t[0] += 5
                return b' '
        f = self.feed(b'')
        f.opener = lambda req, timeout: Slow()
        with mock.patch.object(notesfeed.time, 'monotonic', lambda: t[0]):
            f.tick()
        self.assertLessEqual(t[0], notesfeed.MAX_SECONDS + 5)

    def test_switched_off_asks_nothing(self):
        f = self.feed(notes())
        self.on = False
        f.tick()
        self.assertEqual(self.net.asked, [])
        self.on = True
        with mock.patch.dict(os.environ, {'SWITCHBOARD_RELEASES': 'off'}):
            f.tick()
        self.assertEqual(self.net.asked, [])

    def test_a_damaged_copy_on_disk_is_as_good_as_none(self):
        shipped = models.NOTES
        for raw in ('{', '[]', '{"file": 3}', '{"looked": "x", "file": {"updated": 1}}'):
            (self.dir / notesfeed.FILE).write_text(raw)
            self.feed(urllib.error.URLError('off')).tick()
            self.assertIs(models.NOTES, shipped, raw)

    def test_a_disk_that_takes_nothing_still_shows_the_new_notes(self):
        f = self.feed(notes())
        with mock.patch.object(notesfeed.durable, 'put', side_effect=OSError('full')):
            f.tick()
        self.assertEqual(list(models.NOTES), ['new-1'])

    def test_no_redirect_is_followed(self):
        h = notesfeed.Stay()
        self.assertIsNone(h.redirect_request(None, None, 302, 'x', {}, 'https://elsewhere.example/'))


class TooNewTest(unittest.TestCase):
    def test_only_a_too_new_note_may_have_no_points(self):
        got = models.good_notes({'models': {'a-1': YOUNG}})['a-1']
        self.assertEqual((got['summary'], got['strengths'], got['weaknesses']), ('Too new to say', [], []))
        for change in ({'summary': 'Fine.'}, {'since': None}, {'since': 'soon'}, {'strengths': ['One', 'Two']}, {'sources': []}):
            self.assertEqual(models.good_notes({'models': {'a-1': dict(YOUNG, **change)}}), {}, change)

    def test_one_weakness_is_enough_but_not_one_strength(self):
        has = lambda **kw: 'a-1' in models.good_notes({'models': {'a-1': dict(NOTE, **kw)}})  # noqa: E731
        self.assertTrue(has(weaknesses=['Three']))
        self.assertFalse(has(strengths=['One']))
        self.assertFalse(has(weaknesses=[]))

    def test_no_links_or_markup_in_words(self):
        for text in ('See www.example', 'Read example.com now', 'A **bold** claim', 'Run `this`', 'Good [here](x)', 'One\u2014two', 'So "good"'):
            self.assertEqual(models.good_notes({'models': {'a-1': dict(NOTE, summary=text)}}), {}, text)

    def test_the_sources_name_points_that_exist(self):
        n = copy.deepcopy(NOTE)
        n['sources'][0]['for'] = ['s1', 's2', 'w1', 'w3']
        self.assertEqual(models.problems({'updated': '2027-01-14T00:00:00Z', 'models': {'a-1': n}}, NOW), ['a-1: a point without a source, or a source without its point'])
        self.assertEqual(models.problems(notes(), NOW), [])

    def test_a_date_far_ahead_or_a_broken_hold_is_refused(self):
        for held in ({'a-1': '2099-01-01'}, {'a-1': 5}, {'A b': '2027-01-01'}, ['a-1'], {'a-1': '2027-99-99'}):
            self.assertEqual(models.problems(dict(notes(), held=held), NOW), ['no usable "held" list'], held)
        self.assertEqual(models.problems(dict(notes(), held={'a-1': '2027-01-14'}), NOW), [])
        self.assertEqual(models.problems(notes(new_1=dict(NOTE, checked='2099-01-01')), NOW), ['new-1: a date that is not there yet'])


class SettingTest(unittest.TestCase):
    from tests.test_server_jobs import ServerJobTest as _jobs
    make = _jobs.make
    del _jobs

    def test_the_setting(self):
        import server
        app = self.make()
        self.assertIs(app.prefs()['model_notes_updates'], True)
        self.assertIs(app.post('/api/prefs', {'model_notes_updates': False})['model_notes_updates'], False)
        self.assertIs(app.prefs()['model_notes_updates'], False)
        with self.assertRaises(server.HttpError):
            app.post('/api/prefs', {'model_notes_updates': 'no'})


if __name__ == '__main__':
    unittest.main()
