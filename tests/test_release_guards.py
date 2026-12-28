"""Checks on the release inputs. No installer runs here."""
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


def source(path):
    return (ROOT / path).read_text(encoding='utf-8')


class ReleaseInputs(unittest.TestCase):
    def test_linux_copies_and_checks_the_deb(self):
        release = source('native/scripts/release.py')
        for method in ('do_linux', 'whole'):
            body = release.split('    def ' + method + '(', 1)[1].split('\n    def ', 1)[0]
            self.assertIn('Switchboard-linux-x86_64.deb', body)

    @unittest.skipUnless((ROOT / 'scripts/agents/release/update-mac.sh').is_file(),
                         'private release script is absent from this export')
    def test_mac_checks_both_helpers_before_replacing_either(self):
        script = source('scripts/agents/release/update-mac.sh')
        install = script.index('mv -f "$helper"')
        for check in ('runpy.run_path', '"$T/switchboard-node-mac" --version', 'codesign --verify'):
            self.assertLess(script.index(check), install)
        trap = next(line for line in script.splitlines() if line.startswith('trap '))
        self.assertIn('rm -rf "$APP.new"', trap)
        self.assertIn('EXIT', trap)
        self.assertLess(script.index(trap), script.index('ditto '))

    def test_script_text_does_not_depend_on_windows_default_encoding(self):
        for folder in ('native/scripts', 'scripts'):
            for path in (ROOT / folder).rglob('*.py'):
                if any(part.startswith('.') for part in path.relative_to(ROOT).parts):
                    continue
                with self.subTest(path=path):
                    self.assertNotIn('.read_text()', path.read_text(encoding='utf-8'))

    def test_shared_controls_supply_an_accessible_name(self):
        ui = source('native/crates/sb-desktop/src/ui.rs')
        for name in ('icon_btn', 'caption_btn', 'dropdown', 'drop_menu'):
            body = ui.split('pub fn ' + name + '(', 1)[1].split('\npub fn ', 1)[0]
            self.assertIn('.aria_label(', body, name)
