"""Keep shared user instructions consistent across separately built apps."""
import unittest
from pathlib import Path


def source(path):
    root = Path(__file__).resolve().parents[1]
    if not (root / path.split('/')[0]).is_dir():
        raise unittest.SkipTest('the phone apps are not in this copy')
    return (root / path).read_text(encoding='utf-8')


class DisplayWords(unittest.TestCase):
    def test_home_diagnostics_use_computer(self):
        self.assertIn("computer inventory failed:", source("server/features.py"))
        self.assertIn("no computer's tools are touched", source("server/library.py"))

    def test_waiting_is_distinct_from_answering_or_waking(self):
        for path in ('native/crates/sb-desktop/src/chatpage.rs',):
            with self.subTest(path=path):
                hint = next(line for line in source(path).splitlines() if '15 minutes' in line
                            and ('accessibilityHint' in line or 'aria_label' in line))
                self.assertIn('won’t wake the chat or answer a question', hint)

    def test_older_reading_has_its_own_age_on_all_three_apps(self):
        for path in ('ios/App/Views/ProviderUsage.swift', 'native/crates/sb-core/src/accounts.rs',
                     'android-native/app/src/main/kotlin/dev/switchboard/android/ui/Usage.kt'):
            with self.subTest(path=path):
                words = source(path)
                self.assertIn('Last reading:', words)
                self.assertNotIn('added usage back', words)

    def test_installed_app_and_installer_have_different_instructions(self):
        words = source('ios/App/Views/MachinesView.swift')
        self.assertIn('Get an invitation link', words)
        self.assertIn('New code', words)

    def test_both_switch_recovery_screens_explain_what_stopping_does(self):
        words = source('ios/App/V4/V4ModelSwitch.swift')
        self.assertEqual(words.count('Button("Stop checking",'), 2)
        self.assertEqual(words.count('won’t cancel the switch'), 2)
        self.assertIn('stop checking', source('ios/UITests/EverythingUITests.swift'))

    def test_android_quick_chat_and_model_switch_match_iphone(self):
        android = 'android-native/app/src/main/kotlin/dev/switchboard/android/'
        quick = source(android + 'ui/NewSession.kt')
        for words, path in [('What should the next chat do?', 'ios/Shared/Core/QuickChat.swift'),
                            ('More options', 'ios/App/V4/V4QuickChat.swift')]:
            self.assertIn(words, quick)
            self.assertIn(words, source(path))
        for path in ('ios/App/V4/V4ModelSwitch.swift', android + 'chat/PromptModel.kt'):
            with self.subTest(path=path):
                words = source(path)
                self.assertIn('Model and effort', words)
                self.assertIn('Next message only', words)
                self.assertIn('Drop question and switch now', words)

    def test_android_board_actions(self):
        base = 'android-native/app/src/main/kotlin/dev/switchboard/android/'
        tabs = source(base + 'ui/Inbox.kt')
        self.assertIn('Open tabs', tabs)
        self.assertIn('Close tab', tabs)
        for path in ('chat/ChatPage.kt', 'ui/SessionDetail.kt'):
            self.assertIn('Star chat', source(base + path))
            self.assertIn('Remove star', source(base + path))
        lanes = source('android-native/core/src/main/kotlin/dev/switchboard/core/SubChats.kt')
        for word in ('Warm', 'Cold', 'Quiet', 'Starred', 'Older', 'Group by computer'):
            self.assertIn(word, lanes)
            self.assertIn(word, source('ios/Shared/Core/SubChats.swift'))

    def test_message_search_names_its_scope(self):
        self.assertIn('Search chat messages', source('ios/App/Views/SearchView.swift'))
        for path in ('ios/App/Views/SaidSearchView.swift', 'native/crates/sb-desktop/src/said.rs'):
            self.assertIn('Older helpers search only Claude Code and Codex chats', source(path))
