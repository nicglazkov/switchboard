"""The public page is also the feature inventory used in review."""
from pathlib import Path
import unittest


class PlatformTable(unittest.TestCase):
    def test_release_checks_point_to_their_local_inputs(self):
        import re
        root = Path(__file__).resolve().parents[1]
        folder = root / 'scripts/checks/tries'
        if not folder.is_dir():
            self.skipTest('Private checks are absent from this checkout')
        readme = (folder / 'README.md').read_text(encoding='utf-8')
        for target in re.findall(r'\]\(([^)]+)\)', readme):
            if '://' not in target:
                self.assertTrue((folder / target).exists(), target)
        page = (root / 'docs/release-readiness.md').read_text(encoding='utf-8')
        script = (root / 'scripts/lab/account-scale.py').read_text(encoding='utf-8')
        sizes = re.search(r'for machines in \(([^)]+)\)', script)[1]
        small, medium, large = map(int, sizes.split(','))
        line = next(row for row in page.splitlines() if 'scripts/lab/account-scale.py' in row)
        self.assertIn(f'{small}, {medium} and {large:,} computers', line)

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

    def test_feature_changes_need_a_table_or_a_reason(self):
        import runpy
        check = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'scripts/check-platforms.py'))['check']
        for name in ('agent/sb.py', 'server/features.py', 'ios/App/Chat.swift', 'ios/Shared/Core/Chat.swift',
                     'native/crates/sb-desktop/src/chat.rs', 'android-native/core/src/main/Chat.kt',
                     'android-native/app/src/main/Chat.kt', 'docs/features/chat.md'):
            with self.subTest(name=name):
                self.assertEqual(check({name}, '  '), 1)
                self.assertEqual(check({name, 'docs/platforms.md'}, ''), 0)
                self.assertEqual(check({name}, 'Internal rename only'), 0)
        self.assertEqual(check({'tests/test_platform_table.py'}, ''), 0)

    def test_all_agent_hosts_and_remote_clients_are_documented(self):
        page = (Path(__file__).resolve().parents[1] / 'docs/platforms.md').read_text()
        self.assertIn('not checked', page)
        for name in ('Claude Code', 'Start Codex', 'Antigravity', 'OpenCode', 'GitHub Copilot'):
            windows = 'Planned' if name in ('OpenCode', 'GitHub Copilot') else 'Done'
            self.assertIn(f'| {name} | Done | {windows} | Done | Done |', page)

    def test_prose_only_change_does_not_cover_an_untracked_feature(self):
        import runpy
        from unittest.mock import Mock, patch
        changed = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'scripts/check-platforms.py'))['changed']
        for diff, updated in ((b'+Introduction', False), (b'+| New action |', True)):
            fake = Mock(side_effect=[b'abc', b'docs/platforms.md\0', b'ios/App/New.swift\0', diff])
            with patch.dict(changed.__globals__, git=fake):
                paths = changed('HEAD')
            self.assertIn('ios/App/New.swift', paths)
            self.assertEqual('docs/platforms.md' in paths, updated)
