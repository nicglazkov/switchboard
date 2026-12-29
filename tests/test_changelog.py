"""scripts/changelog.py: reading the grouped release notes out of about.rs and writing CHANGELOG.md from them."""
import importlib.util, os, re, tempfile, unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
spec = importlib.util.spec_from_file_location('changelog', os.path.join(ROOT, 'scripts', 'changelog.py'))
changelog = importlib.util.module_from_spec(spec)
spec.loader.exec_module(changelog)

SOURCE = '''
pub const RELEASES: &[Release] = &[
    (
        "0.2.0",
        &[
            Added(&["Added a thing."]),
            Fixed(&[
                "Windows: fixed a crash when a name has a \\"quote\\" in it.",
                "Removed( is only text here.",
            ]),
        ],
    ),
    ("0.1.0", &[Changed(&["The first version."])]),
];
'''


class Changelog(unittest.TestCase):
    def read(self, source):
        with tempfile.NamedTemporaryFile('w', suffix='.rs', encoding='utf-8', delete=False) as f:
            f.write(source)
        self.addCleanup(os.unlink, f.name)
        return changelog.releases(f.name)

    def test_reads_versions_groups_and_notes(self):
        self.assertEqual(self.read(SOURCE), [
            ('0.2.0', [('Added', ['Added a thing.']),
                       ('Fixed', ['Windows: fixed a crash when a name has a "quote" in it.', 'Removed( is only text here.'])]),
            ('0.1.0', [('Changed', ['The first version.'])]),
        ])

    def test_writes_a_heading_per_version_and_per_group(self):
        text = changelog.render(self.read(SOURCE), {'0.2.0': '2026-01-02', '0.1.0': '2026-01-01'})
        self.assertTrue(text.startswith('# Changelog\n\n'))
        self.assertIn('\n## 0.2.0 (2026-01-02)\n\n### Added\n\n- Added a thing.\n\n### Fixed\n\n- Windows: fixed', text)
        self.assertTrue(text.endswith('\n## 0.1.0 (2026-01-01)\n\n### Changed\n\n- The first version.\n'))

    def test_names_groups_out_of_order_and_long_notes(self):
        self.assertEqual(changelog.problems(self.read(SOURCE)), [])
        swapped = SOURCE.replace('Added(&["Added a thing."]),', 'Removed(&["Removed a thing."]),')
        self.assertIn('0.2.0: groups must be', changelog.problems(self.read(swapped))[0])
        long = SOURCE.replace('The first version.', ' '.join(['word'] * 36) + '.')
        self.assertEqual(len(changelog.problems(self.read(long))), 1)

    def test_release_notes_and_their_source_are_in_the_export(self):
        manifest = os.path.join(ROOT, 'scripts', 'public', 'paths.txt')
        if not os.path.isfile(manifest):
            self.skipTest('The export has no private path list.')
        with open(manifest, encoding='utf-8') as f:
            paths = f.read().splitlines()
        for path in ('CHANGELOG.md', 'scripts/changelog.py', 'native/crates/sb-desktop/src/about.rs'):
            self.assertTrue(any(path == rule or (rule.endswith('/') and path.startswith(rule))
                                for rule in paths), path)

    def test_the_real_notes_follow_the_rules_and_the_file_is_current(self):
        rel = changelog.releases()
        self.assertEqual(changelog.problems(rel), [])
        self.assertGreater(len(rel), 50)
        with open(os.path.join(ROOT, 'native', 'Cargo.toml'), encoding='utf-8') as manifest:
            version = re.search(r'^version = "([^"]+)"', manifest.read(), re.M)[1]
        self.assertEqual(rel[0][0], version)
        for _, notes in rel[0][1]:
            for note in notes:
                self.assertTrue(note.endswith('.'), note)
                self.assertNotIn('!', note)
        # The dates come from git history, which a copy of the repository may not have: take them from the file.
        with open(changelog.OUT, encoding='utf-8') as f:
            cur = f.read()
        days = dict(re.findall(r'^## (\d+\.\d+\.\d+) \((\d{4}-\d\d-\d\d)\)$', cur, re.M))
        self.assertEqual(cur, changelog.render(rel, days))


if __name__ == '__main__':
    unittest.main()
