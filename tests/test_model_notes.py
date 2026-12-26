"""The notes on what each model is good and bad at (server/model_notes.json, docs/model-notes.md): their shape, and that
GET /api/models shows one only for exactly the model it is about."""
import datetime
import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import fleet, models  # noqa: E402

# Every model id the notes may be about: confirmed in a provider's own list on the day they were written. A refresh
# changes this with the notes, so a typed-wrong or made-up id never passes.
CONFIRMED = {
    'claude-opus-5-6', 'claude-fable-5-2', 'claude-sonnet-5-6', 'claude-haiku-5-5', 'claude-opus-5-5', 'claude-sonnet-5-5',
    'gpt-6.3-astra', 'gpt-6.2-astra', 'gpt-6.2-sol', 'gpt-6.1-sol', 'gpt-6.1-terra', 'gpt-6-astra', 'gpt-6-sol',
    'gpt-6-luna', 'gpt-5.6-luna',
    'gemini-4-neon', 'gemini-4-carbon', 'gemini-4-hydrogen', 'gemini-helium',
}
FILE = json.loads((ROOT / 'server' / 'model_notes.json').read_text(encoding='utf-8'))


class NotesFileTest(unittest.TestCase):
    def test_only_known_keys_and_ids(self):
        self.assertEqual(set(FILE), {'updated', 'models'})
        self.assertEqual(set(FILE['models']) - CONFIRMED, set())
        for mid, n in FILE['models'].items():
            self.assertEqual(set(n), {'summary', 'strengths', 'weaknesses', 'checked', 'sources'}, mid)
            for s in n['sources']:
                self.assertEqual(set(s), {'url', 'for'}, mid)

    def test_lengths_and_plain_words(self):
        for mid, n in FILE['models'].items():
            self.assertTrue(1 <= len(n['summary'].split()) <= 15, (mid, n['summary']))
            for side in ('strengths', 'weaknesses'):
                self.assertTrue((2 if side == 'strengths' else 1) <= len(n[side]) <= 4, (mid, side))
                for p in n[side]:
                    self.assertTrue(1 <= len(p.split()) <= 6, (mid, p))
            for text in [n['summary'], *n['strengths'], *n['weaknesses']]:
                self.assertNotRegex(text, '[\u2013\u2014"\u201c\u201d]', mid)
            datetime.date.fromisoformat(n['checked'])

    def test_no_point_says_the_summary_again(self):
        for mid, n in FILE['models'].items():
            for p in n['strengths'] + n['weaknesses']:
                self.assertNotIn(p.lower().rstrip('.'), n['summary'].lower(), mid)

    def test_every_point_has_a_source(self):
        for mid, n in FILE['models'].items():
            points = {f's{i + 1}' for i in range(len(n['strengths']))} | {f'w{i + 1}' for i in range(len(n['weaknesses']))}
            named = [p for s in n['sources'] for p in s['for']]
            self.assertEqual(set(named), points, mid)
            for s in n['sources']:
                self.assertRegex(s['url'], r'^https://[^\s"]+$', mid)
            self.assertEqual(len({s['url'] for s in n['sources']}), len(n['sources']), mid)


class ChecksTest(unittest.TestCase):
    GOOD = {'summary': 'A model.', 'strengths': ['One', 'Two'], 'weaknesses': ['One', 'Two'], 'checked': '2026-12-25',
            'sources': [{'url': 'https://example.com/a', 'for': ['s1']}]}

    def test_the_shipped_file_loses_nothing(self):
        self.assertEqual(set(models.good_notes(FILE)), set(FILE['models']))
        self.assertEqual(models.problems(FILE, models.notes_time(FILE)), [])

    def test_a_file_of_the_wrong_shape_has_no_notes(self):
        for data in ({}, [], None, 3, 'models', {'models': []}, {'models': None}, {'models': {'a-1': None}}):
            self.assertEqual(models.good_notes(data), {}, data)

    def test_a_bad_note_is_left_out_alone(self):
        bad = [{k: v for k, v in self.GOOD.items() if k != missing} for missing in self.GOOD]
        for k, v in (('summary', 3), ('summary', 'word ' * 16), ('summary', 'x' * 10000), ('summary', 'see https://example.com'),
                     ('summary', '<b>bold</b>'), ('strengths', 'One'), ('strengths', ['One']), ('strengths', ['One', None]),
                     ('weaknesses', ['One', 'x' * 500]), ('checked', 'today'), ('sources', []), ('sources', ['https://example.com']),
                     ('sources', [{'url': 'javascript:alert(1)'}]), ('sources', [{'url': 7}])):
            bad.append(dict(self.GOOD, **{k: v}))
        for n in bad:
            self.assertEqual(list(models.good_notes({'models': {'bad-1': n, 'good-1': self.GOOD}})), ['good-1'], n)

    def test_a_damaged_file_still_starts(self):
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / 'model_notes.json'
            self.assertEqual(models._load_notes(f), {})
            for text in ('{', '{}', '[]', '[' * 100000, '{"models": {"a-1": {}}}'):
                f.write_text(text)
                self.assertEqual(models._load_notes(f), {}, text[:30])
            f.write_bytes(b'\xff\xfe')
            self.assertEqual(models._load_notes(f), {})


def machine(**kw):
    ids = ('claude-fable-5-2', 'claude-opus-5-6', 'claude-sonnet-5-6', 'claude-opus-5-5', 'claude-opus-7')
    cat = {'fetched': 1, 'targets': {'fable': 'claude-fable-5-2', 'opus': 'claude-opus-5-6', 'sonnet': 'claude-sonnet-5-6'},
           'models': [{'id': i, 'name': i, 'main': i != 'claude-opus-5-5'} for i in ids]}
    return dict({'models': {'aliases': ['fable', 'opus', 'sonnet'], 'catalog': cat}, 'sessions': []}, **kw)


def abouts(view):
    return {m['id']: m.get('about') for m in view['models'] + view['more']}


class AboutTest(unittest.TestCase):
    def test_an_alias_gets_the_note_of_what_it_stands_for(self):
        got = abouts(models.view([machine()]))
        self.assertEqual(got['opus'], models.NOTES['claude-opus-5-6'])
        self.assertEqual(got['claude-opus-5-5'], models.NOTES['claude-opus-5-5'])
        self.assertEqual(set(got['opus']), {'summary', 'strengths', 'weaknesses', 'checked', 'sources'})
        self.assertTrue(all(isinstance(u, str) for u in got['opus']['sources']))
        self.assertIsNone(got['claude-opus-7'])

    def test_never_an_old_note_on_a_newer_version(self):
        got = abouts(models.view([machine(sessions=[{'model': 'claude-opus-6-1'}])]))
        self.assertIsNone(got['opus'])

    def test_no_catalog_means_nobody_knows_what_an_alias_is(self):
        got = abouts(models.view([{'models': {'aliases': ['opus']}, 'sessions': [{'model': 'claude-opus-5-6'}]}]))
        self.assertIsNone(got['opus'])
        self.assertEqual(set(abouts(models.view([])).values()), {None})

    def test_codex(self):
        ids = ('gpt-6.3-astra', 'gpt-6.3', 'gpt-6.3-astra-mini', 'gpt-9-astra')
        m = [{'accounts': [{'id': 'c', 'agent': 'codex', 'models': [{'id': i} for i in ids]}]}]
        for view in (models.codex_view(m), models.account_view(m, 'c')):
            self.assertEqual([i for i, a in abouts(view).items() if a], ['gpt-6.3-astra'])

    def test_an_endpoint_accounts_model_has_no_note(self):
        m = [{'accounts': [{'id': 's', 'metered': True, 'models': [{'id': 'claude-opus-5-6'}]}]}]
        self.assertEqual(abouts(models.account_view(m, 's')), {'claude-opus-5-6': None})


AGY = [('gemini-4-neon-high', 'Gemini Neon (High)'), ('gemini-4-neon-low', 'Gemini Neon (Low)'),
       ('gemini-pro-orchestrator', 'Orchestrator (Carbon)'), ('claude-opus-5-5-medium', 'Claude Opus 5.5 (Medium)'),
       ('gemini-5-neon-high', 'Gemini 5 Neon (High)')]


class AgyViewTest(unittest.TestCase):
    def test_one_row_a_model_with_its_efforts_and_notes(self):
        d = fleet.clean_acp({'state': 'ok', 'models': [{'id': i, 'label': n} for i, n in AGY] + [{'id': '--x', 'label': 'x'}, 5]}, 'antigravity')
        r = models.acp_view([{'antigravity': d}, {'antigravity': d}, {}], 'antigravity')
        self.assertEqual([(m['id'], m['label'], m.get('efforts')) for m in r['models']], [
            ('gemini-4-neon', 'Gemini Neon', ['low', 'high']), ('gemini-pro-orchestrator', 'Orchestrator (Carbon)', None),
            ('claude-opus-5-5', 'Claude Opus 5.5', ['medium']), ('gemini-5-neon', 'Gemini 5 Neon', ['high'])])
        self.assertEqual([m['id'] for m in r['models'] if 'about' in m], ['gemini-4-neon', 'claude-opus-5-5'])
        self.assertEqual((r['ok'], r['source'], r['agent'], r['more'], r['efforts']),
                         (True, 'antigravity', 'antigravity', [], ['low', 'medium', 'high']))
        self.assertNotIn('models', fleet.acp_view(d, 'darwin', 'antigravity'))

    def test_no_list_is_an_empty_one(self):
        r = models.acp_view([{'antigravity': fleet.clean_acp({'state': 'ok'}, 'antigravity')}], 'antigravity')
        self.assertEqual((r['models'], r['source']), ([], 'fallback'))


if __name__ == '__main__':
    unittest.main()
