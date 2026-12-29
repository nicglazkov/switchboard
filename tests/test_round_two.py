"""Wiring checks for app-only views, plus the installer stand-ins' shutdown path."""
from pathlib import Path
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
IOS = ROOT / 'ios' / 'App'
DESKTOP = ROOT / 'native' / 'crates' / 'sb-desktop' / 'src'


class Views(unittest.TestCase):
    def test_machine_details_start_both_reads_without_waiting_for_either(self):
        view = (DESKTOP / 'settings.rs').read_text(encoding='utf-8')
        body = view.split('    fn load_machine(', 1)[1].split('\n    }', 1)[0]
        tasks = body.split('cx.spawn(')[1:]
        self.assertEqual(len(tasks), 2)
        for method in ('machine_caps', 'machine_mcp'):
            self.assertEqual(body.count(method + '('), 1)
            task, = [t for t in tasks if method + '(' in t]
            self.assertNotIn('.await', task.split(method, 1)[0])
            self.assertIn('epoch != v.app.read(cx).prefs_epoch', task)

    @unittest.skipUnless((IOS / 'Model/AppModel.swift').is_file(), 'iOS sources are absent from this export')
    def test_phone_pressure_releases_old_conversations_and_pictures(self):
        root = (IOS / 'RootView.swift').read_text(encoding='utf-8')
        self.assertIn('model.releaseCaches()', root.split('didReceiveMemoryWarningNotification', 1)[1].split('}', 1)[0])
        model = (IOS / 'Model/AppModel.swift').read_text(encoding='utf-8')
        cleanup = model.split('func releaseCaches()', 1)[1].split('\n    }', 1)[0]
        for action in ('TranscriptCache.clear()', 'releaseImages()', 'releasePreviews()', 'cachedHistory.removeAll()'):
            self.assertIn(action, cleanup)

    @unittest.skipUnless((IOS / 'V4/V4Entries.swift').is_file(), 'iOS sources are absent from this export')
    def test_table_width_scan_is_outside_the_row_loop(self):
        block = (IOS / 'V4/V4Entries.swift').read_text(encoding='utf-8').split('struct TableBlock:', 1)[1]
        table = block.split('private var table:', 1)[1].split('private func text(', 1)[0]
        before_rows, per_row = table.split('ForEach', 1)
        self.assertIn('let columns = max(1, rows.reduce', before_rows)
        self.assertNotIn('rows.reduce', per_row)

    @unittest.skipUnless((IOS / 'Model/OpenTab.swift').is_file(), 'iOS sources are absent from this export')
    def test_new_target_drops_the_previous_account_and_diff(self):
        tab = (IOS / 'Model/OpenTab.swift').read_text(encoding='utf-8')
        self.assertEqual(tab.count('moved(model, from: old)'), 3)
        move = tab.split('private func moved(', 1)[1].split('model.moveUploads', 1)[0]
        for reset in ('target.runs = nil', 'changes = ChatChanges()'):
            self.assertLess(move.index('guard old != id'), move.index(reset))

    def test_android_moves_folds_even_without_a_draft(self):
        app = ROOT / 'android-native/app/src/main/kotlin/dev/switchboard/android'
        if not (app / 'model/AppModel.kt').is_file() or not (app / 'ui/Flags.kt').is_file():
            self.skipTest('Android sources are absent from this export')
        move = (app / 'model/AppModel.kt').read_text(encoding='utf-8').split('fun moveHeld(', 1)[1]
        self.assertLess(move.index('moveFold(old, target.key)'), move.index('mine.isEmpty()'))
        self.assertIn('model.moveFold(key,', (app / 'ui/Flags.kt').read_text(encoding='utf-8'))

    def test_job_summary_names_the_queue(self):
        page = (DESKTOP / 'master.rs').read_text(encoding='utf-8')
        self.assertNotIn('·', page)
        self.assertNotIn('merges pending', page)
        self.assertIn('waiting to merge', page)

    @unittest.skipUnless((IOS / 'Views/MachinesView.swift').is_file(), 'iOS sources are absent from this export')
    def test_phone_can_fold_the_list_again(self):
        page = (IOS / 'Views/MachinesView.swift').read_text(encoding='utf-8')
        self.assertIn('showAll ? all : Array(all.prefix(', page)
        self.assertIn('Button(showAll ? "Show fewer" : "Show all") { showAll.toggle()', page)

    @unittest.skipUnless((IOS / 'V4/ChatUploads.swift').is_file() and (IOS / 'V4/V4Entries.swift').is_file(),
                         'iOS sources are absent from this export')
    def test_attachment_position_tracks_visible_order(self):
        page = (IOS / 'V4/ChatUploads.swift').read_text(encoding='utf-8')
        self.assertIn('batch.tiles.enumerated()', page)
        self.assertIn('tileView(tile, position: index + 1)', page)
        self.assertIn(r'.accessibilityValue("\(position) of \(batch.tiles.count)")', page)
        note = (IOS / 'V4/V4Entries.swift').read_text(encoding='utf-8').split('struct NoteLine:', 1)[1]
        self.assertNotIn('.lineLimit(', note)
        self.assertIn('.fixedSize(horizontal: false, vertical: true)', note)

    def test_android_chat_details_can_be_read_in_full(self):
        app = ROOT / 'android-native/app/src/main/kotlin/dev/switchboard/android'
        if not (app / 'chat/ChatEntries.kt').exists():
            self.skipTest('Android sources are absent from this export')
        entries = (app / 'chat/ChatEntries.kt').read_text(encoding='utf-8')
        self.assertNotIn('maxLines', entries.split('fun NoteLine(', 1)[1].split('fun EntryView(', 1)[0])
        self.assertIn('note is ChatNote.Error) p.red', entries)
        self.assertIn('copyText(context, model, paste)', entries)
        self.assertIn('if (stacked || open)', entries)
        self.assertNotIn('Modifier.width(34.dp)', entries.split('fun DiffBlock(', 1)[1].split('fun ReadsLine(', 1)[0])
        file_diff = (app / 'chat/ChatChanges.kt').read_text(encoding='utf-8').split('fun DiffLine(', 1)[1]
        self.assertIn('widthIn(min = 44.dp)', file_diff)
        tray = (app / 'terminal/TerminalScreen.kt').read_text(encoding='utf-8').split('fun AttachTray(', 1)[1]
        self.assertIn('.verticalScroll(', tray.split('fun Suggestions(', 1)[0])

    def test_test_servers_exit_when_owner_is_gone(self):
        from tests.test_install_server import GOOD_SERVER
        from tests.test_install_windows import SERVER
        for script in (GOOD_SERVER, SERVER):
            alive = mock.Mock(side_effect=[True, False])
            scope = {}
            with mock.patch('runpy.run_path', return_value={'_pid_alive': alive}), \
                    mock.patch('threading.Event') as event, mock.patch('os._exit') as exit_server:
                exec(script.split('threading.Thread(', 1)[0], scope)
                scope['alive'] = alive  # (a real, living owner would keep the loop going and fill the memory)
                scope['watch_owner']()
                self.assertEqual(alive.call_count, 2)
                event.return_value.wait.assert_called_once()
                exit_server.assert_called_once_with(0)
