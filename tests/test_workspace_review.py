"""Offline contracts for the desktop review. Never starts the picture build."""
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'native/scripts/workspace_review.py'
D = ROOT / 'native/crates/sb-desktop/src'
LAB = ROOT / 'design-lab/workspace-actions'


@unittest.skipUnless(SCRIPT.exists() and (LAB / 'inventory.js').exists(), 'Private review fixtures')
class DesktopReview(unittest.TestCase):
    def test_native_pairs_and_all_settings(self):
        review = runpy.run_path(str(SCRIPT))
        frames = list(review['plan'](('studio/c', 'studio/x'), review['SIZES'], review['THEMES']))
        self.assertEqual(len({row[3] for row in frames}), 720)
        for i in range(0, len(frames), 20):
            page = frames[i:i + 20]
            self.assertEqual(''.join(row[-1] for row in page), 'AAAAABBBBB' * 2)
            self.assertEqual([row[5] for row in page[:5]], [row[5] for row in page[5:10]])
        self.assertEqual(frames[0][4], 'formatted=studio/c')
        self.assertEqual(frames[5][4], 'grid=studio/c')
        self.assertEqual(len({r[4] for r in frames if r[4].startswith('settings=')}), 16)
        with self.assertRaises(ValueError):
            list(review['groups']('not a key', 'studio/x'))

    def test_matched_text_sizes_do_not_overwrite_each_other(self):
        review = runpy.run_path(str(SCRIPT))
        args = (('desk/c', 'desk/x'), ['900x600'], ['harbor-dark'])
        base = list(review['plan'](*args))
        seen = set()
        for scale in (100, 115, 130, 150):
            rows = list(review['plan'](*args, text_size=scale))
            self.assertEqual([r[4:] for r in rows], [r[4:] for r in base])
            names = {r[3] for r in rows}
            self.assertTrue(seen.isdisjoint(names))
            seen.update(names)
        self.assertEqual(len(seen), 240)
        with self.assertRaises(ValueError):
            list(review['plan'](*args, text_size=90))

    def test_full_size_links_and_missing_images(self):
        review = runpy.run_path(str(SCRIPT))
        frames = list(review['plan'](('studio/c', 'studio/x'), ['900x600'], ['graphite-light']))[:20]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            self.assertEqual(len(review['gallery'](path, frames)), 20)
            for row in frames:
                (path / (row[3]+'.png')).write_bytes(b'fixture')
            self.assertFalse(review['gallery'](path, frames))
            page = (path/'index.html').read_text(encoding='utf8')
            self.assertEqual(re.findall('href="([^"]+)"', page), re.findall('src="([^"]+)"', page))
            self.assertEqual(page.count('target="_blank"'), 20)

    def test_action_and_settings_inventory(self):
        data = (LAB / 'inventory.js').read_text(encoding='utf8')
        actions = (D.parent.parent / 'sb-core/src/actions.rs').read_text(encoding='utf8')
        body = actions.split('pub enum ActionId {')[1].split('}')[0]
        for key in re.findall(r'^    (\w+),', body, re.M):
            self.assertIn('["Chatactions","' + key + '"]', data.replace(' ', ''))
        self.assertEqual(data.count('["Settings",'), 16)

    def test_state_labels_and_public_table(self):
        states = json.loads((ROOT / 'scripts/chat_states.json').read_text(encoding='utf8'))
        lanes = (D/'lanes.rs').read_text(encoding='utf8')
        for key in ('need', 'run', 'warm', 'cold', 'idle'):
            self.assertIn('chat_states::' + key.upper(), lanes)
            self.assertIn('**' + states[key][0] + '**', (ROOT/'docs/concepts/chat-states.md').read_text(encoding='utf8'))
        self.assertIn('docs/platforms.md', (ROOT/'scripts/public/paths.txt').read_text().splitlines())

    def test_copy_matches_the_actions(self):
        screens = (D.parent.parent / 'sb-install/src/ui/screens.rs').read_text(encoding='utf8')
        self.assertIn('Skip the tour', screens)
        self.assertNotIn('Skip to options', screens)
        self.assertNotIn('with a terminal".into()', (D/'chrome.rs').read_text(encoding='utf8'))
        self.assertIn('Reload flags', (D/'flagsui.rs').read_text(encoding='utf8'))
        self.assertIn('Retry sign-in', (D/'accounts.rs').read_text(encoding='utf8'))

    def test_menu_and_shortcut_inventory_matches_native_controls(self):
        data = (LAB / 'inventory.js').read_text(encoding='utf8')
        keys = set()
        for path in D.rglob('*.rs'):
            pairs = re.findall(r'KeyBinding::new\("([^"]+)", ([\w:]+),', path.read_text(encoding='utf8'))
            for key, action in pairs:
                name = action.split('::')[-1]
                keys.add(key + '  →  ' + ('Handled by the focused control' if name == 'NoAction' else name))
        self.assertEqual(set(re.findall(r'"([^"]*  →  [^"]*)"', data)), keys)
        menus = (D / 'menubar.rs').read_text(encoding='utf8')
        for title in re.findall(r'MenuItem::(?:action|os_submenu)\("([^"]+)"', menus):
            self.assertIn('"' + title.split(chr(92))[0] + '"', data)

    def test_last_acp_choices_come_from_the_actual_request(self):
        sheet = (D / 'sheet.rs').read_text(encoding='utf8')
        save = sheet.split('let last_chat = (', 1)[1].split('if self.timing', 1)[0]
        for field in ('account', 'model', 'effort'):
            self.assertRegex(save, r'if agy \|\| self.extra.is_some\(\) \{\s*req\.' + field)
        self.assertIn('last_acp_request = agy', sheet)

    def test_phone_setup_uses_live_steps_and_respects_motion(self):
        views = ROOT / 'ios/App/Views'
        if not (views / 'SetupIllustration.swift').exists():
            self.skipTest('No phone sources')
        for page in ('JoinHomeView', 'PhoneSetupView'):
            self.assertIn('SetupIllustration(step:', (views / (page + '.swift')).read_text(encoding='utf8'))
        self.assertIn('step.animates(active: phase == .active, reduceMotion: reduceMotion)',
                      (views / 'SetupIllustration.swift').read_text(encoding='utf8'))

    def test_quick_start_uses_the_same_upload_and_inbox(self):
        app = ROOT / 'android-native/app/src/main/kotlin/dev/switchboard/android'
        if not (app / 'ui/NewSession.kt').exists():
            self.skipTest('No Android sources')
        sheet = (app / 'ui/NewSession.kt').read_text(encoding='utf8')
        for part in ('requestDragAndDropPermissions', 'primaryClip', 'model.inbox.asking', 'model.openTerminal(chat)',
                     'form.quickLimit(model.machines, model.now)', 'store.quick(model.machines, model.openAfter)'):
            self.assertIn(part, sheet)
        self.assertEqual(sheet.count('draft.upload(model, context, files)'), 3)
        upload = (app / 'model/DraftUpload.kt').read_text(encoding='utf8')
        self.assertIn('invokeOnCompletion { release() }', upload)

    def test_background_close_keeps_board_and_explicit_quit_removes_tray(self):
        view = (D / 'view.rs').read_text(encoding='utf8')
        close = view.split('fn close_board(', 1)[1].split('fn on_close_window(', 1)[0]
        self.assertIn('settings.background_alerts', close)
        self.assertIn('window.minimize_window()', close)
        self.assertIn('self.ask_before_quit', close)
        self.assertIn('status_item::show(None)', (D / 'main.rs').read_text(encoding='utf8'))
        self.assertIn('settings.background_alerts = !', (D / 'settings.rs').read_text(encoding='utf8'))

    def test_workspace_handoff_maps_each_original_action_once(self):
        docs = ROOT / 'docs'
        original = (docs / 'specs/2026-12-24-feature-push/apps-and-parity.md').read_text(encoding='utf-8')
        matrix = original.split('## 1. Parity matrix', 1)[1].split('## 2.', 1)[0]
        actions = [int(n) for n in re.findall(r'^\| (\d+) \|', matrix, re.M)]
        handoff = (docs / 'workspace-parity.md').read_text(encoding='utf-8')
        groups = re.findall(r'^\| (\d+) to (\d+) \| [^|]+ \| [^|]+ \|$', handoff, re.M)
        self.assertTrue(actions)
        self.assertEqual(actions, [n for a, b in groups for n in range(int(a), int(b) + 1)])

    def test_roadmap_copy_is_separate_from_the_private_review_steps(self):
        draft = (ROOT / 'docs/plans/roadmap-draft.md').read_text(encoding='utf-8')
        public = draft.split("# What we're working on", 1)[1]
        self.assertIn('feature request form', public)
        self.assertNotRegex(public, r'https?://|#\d+|\]\(')

    def test_setup_scenes_use_real_progress_and_reopen_from_settings(self):
        source = (D / 'serversetup.rs').read_text(encoding='utf8')
        scene = source.split('pub fn setup_scene(', 1)[1].split('let far =', 1)[0]
        for step in ('Account', 'Phone', 'Computers', 'Chat', 'Options'):
            self.assertIn('Page::' + step + ' => Step::' + step, scene)
        self.assertIn('filter(|x| x.state == StepState::Done).count()', source)
        self.assertIn('Page::Running if s.slow => Link::Stalled(s.part())', source)
        self.assertIn('Self::setup_again(t)', (D / 'settings_server.rs').read_text(encoding='utf8'))
