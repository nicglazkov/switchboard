"""Accessibility check for #209: fail if desktop controls lack screen-reader roles or labels."""
import re, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / 'native' / 'crates' / 'sb-desktop' / 'src'
AUDITED = tuple(sorted(path.relative_to(DESKTOP) for path in DESKTOP.rglob('*.rs')))


def _unlabeled_calls(path, pattern):
    """Return [(line_no, snippet)] for every matching control call lacking `.aria_label(` within its builder chain."""
    lines = path.read_text(encoding='utf-8').splitlines()
    missing = []
    for i, line in enumerate(lines):
        if not re.search(pattern, line):
            continue
        # Look ahead up to 10 lines within the same builder chain for .aria_label(
        window = '\n'.join(lines[i:min(len(lines), i + 10)])
        if '.aria_label(' not in window:
            missing.append((i + 1, line.strip()))
    return missing


class DesktopA11yTest(unittest.TestCase):
    def test_shared_ui_primitives_set_roles_states_and_reduced_motion(self):
        src = (DESKTOP / 'ui.rs').read_text(encoding='utf-8')
        for fn_name, required in (
            ('pub fn dropdown(', ('aria_expanded(open)', 'aria_label')),
            ('pub fn focusable(', ('tab_index(0)', 'focus_visible')),
            ('pub fn focusable_flat(', ('tab_index(0)', 'focus_visible')),
            ('pub fn ghost(', ('Role::Button', 'aria_label')),
            ('pub fn line_btn(', ('Role::Button',)),
            ('pub fn primary_btn(', ('Role::Button',)),
            ('pub fn icon_btn(', ('Role::Button',)),
            ('pub fn seg_btn(', ('Role::RadioButton', 'aria_selected')),
            ('pub fn switch(', ('Role::Switch', 'aria_toggled')),
            ('pub fn check_chip(', ('Role::CheckBox', 'aria_toggled', 'aria_label')),
            ('pub fn check_line(', ('Role::CheckBox', 'aria_toggled', 'aria_label')),
            ('pub fn pulse_icon(', ('reduce_motion()',)),
            ('pub fn rise<', ('reduce_motion()',)),
            ('pub fn spinner(', ('reduce_motion()',)),
        ):
            idx = src.find(fn_name)
            self.assertNotEqual(idx, -1, f'missing {fn_name} in ui.rs')
            block = src[idx:idx + 1200]
            for token in required:
                self.assertIn(token, block, f'{fn_name} in ui.rs must include {token}')

    def test_new_chat_terminal_and_quick_controls(self):
        for file, start, markers in [
                ("sheetmore.rs", "let head = ui::focusable", ('.id("nw-more")', '.aria_expanded(open)', '.aria_label(')),
                ("chrome.rs", "pub fn add_menu(", ('ui::focusable(', '.aria_label(')),
                ("palette.rs", ' .id(("pal-row", i))', ('Role::ListBoxOption', '.aria_selected(on)', '.aria_label(')),
                ("sheetquick.rs", '"quick-files"', ('.aria_label("Attach files")',)),
                ("sheetquick.rs", '"quick-paste"', ('.aria_label("Paste file")',))]:
            source = (DESKTOP / file).read_text(encoding='utf-8')
            section = source[source.index(start):][:1200]
            for marker in markers:
                self.assertIn(marker, section, file)

    def test_every_icon_button_in_core_views_has_aria_label(self):
        bad = []
        for name in AUDITED:
            for ln, snip in _unlabeled_calls(DESKTOP / name, r'\bui::icon_btn\('):
                bad.append(f'{name}:{ln}: {snip}')
        self.assertEqual(bad, [], 'Unlabeled ui::icon_btn calls found:\n' + '\n'.join(bad))

    def test_workflow_choices_are_named_focusable_and_expose_state(self):
        for name, cases in {
            "sheet": {"nw-rec-": "selected", "fx-": "expanded", "fr-{}": "selected",
                      "nw-cr-": "", "nw-br-{}": "", "fr-home": "selected"},
            "lanes": {"sent-{m}": "expanded", "sent-n-": "selected", "sent-f-": "",
                      "q-hist-": "", "from-{}": "", "flags-{}": "", "q-{}": "selected"},
            "settings": {"st-season-prev": "selected", "st-m-{}": "", "st-crumb-": "", "st-dir-{i}": ""},
            "settings_shared": {"sf-copy-": "selected"},
            "switcher": {"div().id(ID)": "expanded", "sw-add-": "", "ui::focusable(row, t)": "selected"},
        }.items():
            src = (DESKTOP / (name + ".rs")).read_text(encoding="utf-8")
            for key, state in cases.items():
                with self.subTest(view=name, control=key):
                    pos = src.index(key if "(" in key else '"' + key)
                    block = src[pos - 85:pos + 310]
                    self.assertIn("ui::focusable", block)
                    self.assertIn(".role(", block)
                    self.assertIn(".aria_label(", block)
                    if state:
                        self.assertIn(".aria_" + state + "(", block)

    def test_each_question_choice_can_be_read_and_reached(self):
        source = (DESKTOP / "askcard.rs").read_text(encoding="utf-8")
        choice = source.split('format!("ask-q{qi}', 1)
        self.assertIn("ui::focusable_flat", choice[0][-60:])
        for value in ("aria_label", "Role::CheckBox", "aria_toggled", "Role::RadioButton", "aria_selected"):
            self.assertIn(value, choice[1].split(".on_click", 1)[0])
        self.assertEqual(_unlabeled_calls(DESKTOP / "askcard.rs", r"\bbtn\(&t,"), [])

    def test_update_chip_has_a_button_role_and_live_label(self):
        chip = (DESKTOP / 'update.rs').read_text(encoding='utf-8').split('.id("update-chip")')[1].split('.on_click')[0]
        self.assertIn('Role::Button', chip)
        self.assertIn('.aria_label(label.clone())', chip)

    def test_every_switch_in_core_views_has_aria_label(self):
        bad = []
        for name in AUDITED:
            for ln, snip in _unlabeled_calls(DESKTOP / name, r'\bui::switch\('):
                bad.append(f'{name}:{ln}: {snip}')
        self.assertEqual(bad, [], 'Unlabeled ui::switch calls found:\n' + '\n'.join(bad))

    def test_board_cards_settings_nav_and_needs_you_have_roles_and_labels(self):
        lanes = (DESKTOP / 'lanes.rs').read_text(encoding='utf-8')
        self.assertIn('Role::ListBoxOption', lanes)
        self.assertIn('.aria_selected(on)', lanes)
        settings = (DESKTOP / 'settings.rs').read_text(encoding='utf-8')
        self.assertIn('Role::Tab', settings)
        ask = (DESKTOP / 'askcard.rs').read_text(encoding='utf-8')
        self.assertIn('Role::CheckBox', ask)
        self.assertIn('aria_toggled(', ask)
        specs_dir = ROOT / 'docs' / 'specs'
        if specs_dir.is_dir():
            doc = specs_dir / '2026-12-24-feature-push' / 'desktop-accessibility.md'
            self.assertTrue(doc.is_file())


if __name__ == '__main__':
    unittest.main()
