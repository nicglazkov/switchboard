"""Accessibility check for #209: fail if desktop controls lack screen-reader roles or labels."""
import re, unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / 'native' / 'crates' / 'sb-desktop' / 'src'
AUDITED = tuple(sorted(path.relative_to(DESKTOP) for path in DESKTOP.rglob('*.rs')))


def _controls(source):
    """Walk complete GPUI chains. A label on a child or sibling names only that control."""
    flat = list(source)
    stack = []
    ends = {}
    # Ignore parentheses and builder-looking text in strings and comments.
    tokens = r'//[^\n]*|/\*.*?\*/|r#".*?"#|"(?:[^"\\]|\\.)*"|\x27.\x27|[()]'
    for token in re.finditer(tokens, source, re.S):
        start = token.start()
        if token[0] == '(':
            stack.append(start)
        elif token[0] == ')' and stack:
            ends[stack.pop()] = start
        else:
            flat[start:token.end()] = ' ' * len(token[0])
    flat = ''.join(flat)
    method = re.compile(r'\s*\.\s*(\w+)\s*\(')
    seen = set()
    for call in re.finditer(r'\b(?:\w+::)*\w+\s*(?=\()', flat):
        if call.start() in seen or call.end() not in ends:
            continue
        end = ends[call.end()] + 1
        methods = []
        while True:
            step = method.match(flat, end)
            if not step or step.end() - 1 not in ends:
                break
            seen.add(step.start(1))
            end = ends[step.end() - 1] + 1
            methods.append(('aria_label' if step[1] == 'control_name' else step[1], source[step.end():end - 1].strip()))
        if methods or call[0].strip().endswith(('ui::icon_btn', 'ui::switch', 'InputState::new', 'TextareaState::new')):
            yield call.start(), call[0].strip(), source[call.end() + 1:ends[call.end()]], methods


def _ghost_has_label(args):
    # Only the third argument names the button. Skip commas inside IDs and text.
    depth = 0
    start = index = 0
    for match in re.finditer(r'"(?:[^"\\]|\\.)*"|[(){}\[\],]', args + ','):
        token = match[0]
        if token in '([{':
            depth += 1
        elif token in ')]}':
            depth -= 1
        elif token == ',' and not depth:
            if index == 2:
                label = args[start:match.start()].strip()
                return bool(re.match(r'Some\s*\(', label) and not re.fullmatch(r'Some\(\s*"\s*"\s*\)', label))
            index += 1
            start = match.end()
    return False


def _empty_name(value):
    return not value or re.fullmatch(r'(?:"\s*"(?:\.into\(\)|\.to_string\(\)|\.to_owned\(\))?|(?:String|SharedString)::new\(\))', value)


def _missing_names(source):
    for pos, name, args, methods in _controls(source):
        # Fully qualified helpers and imported constructors have the same requirements.
        if '::ui::' in name:
            name = 'ui::' + name.rsplit('::ui::', 1)[1]
        if name.endswith(('::InputState::new', '::TextareaState::new')):
            name = '::'.join(name.split('::')[-2:])
        fields = dict(methods)
        label = fields.get('aria_label')
        if label is not None:
            if _empty_name(label):
                yield pos
            continue
        if name in ('ui::switch', 'ui::icon_btn'):
            yield pos
        elif name in ('div', 'gpui::div', 'ui::focusable', 'ui::focusable_flat'):
            if name.startswith('ui::') and not args.lstrip().startswith(('div(', 'gpui::div(')):
                continue  # Reused row, labeled when built.
            if 'on_click' in fields or 'on_mouse_up' in fields or 'tab_index' in fields or re.search(
                    r'Role::(Button|Tab|Link|Switch|CheckBox|RadioButton|ListBoxOption)\b', fields.get('role', '')):
                yield pos
        elif name in ('ui::line_btn', 'ui::primary_btn', 'ui::seg_btn', 'ui::ghost'):
            # A text button has a native text child. Icon and keyboard hints alone are silent.
            if name == 'ui::ghost' and _ghost_has_label(args):
                continue
            if ('on_click' in fields or 'on_mouse_up' in fields) and not any(
                    key == 'child' and value and not re.match(
                        r'(?:ui::(?:icon|kbd|kbd_in|spinner)|div|svg)\s*\(|"\s*"$', value)
                    for key, value in methods):
                yield pos
        elif name in ('InputState::new', 'TextareaState::new'):
            hint = fields.get('placeholder')
            if _empty_name(hint):
                yield pos


class DesktopA11yTest(unittest.TestCase):
    def test_shared_ui_primitives_set_roles_states_and_reduced_motion(self):
        src = (DESKTOP / 'ui.rs').read_text(encoding='utf-8')
        for fn_name, required in (
            ('pub fn link(', ('Role::Link', 'aria_label')),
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

    def test_voice_preferences_live_in_chat_settings(self):
        call = (DESKTOP / "voice/mod.rs").read_text(encoding="utf-8")
        settings = (DESKTOP / "settings.rs").read_text(encoding="utf-8")
        for text in ('"voice-helper"', '"Press each turn"', 'Talk shortcut {k}'):
            self.assertNotIn(text, call)
            self.assertIn(text, settings)
        self.assertIn('.child(self.voice_settings(t, cx))', settings)
        self.assertIn('The shortcut and board helper change now.', settings)
        self.assertIn('.id("call-chats")', call)
        self.assertIn('.id("call-words")', call)
        self.assertIn('.aria_expanded(self.selecting)', call)
        self.assertIn('focus_count_once(&count.focus_once, in_panel)', call)

    def test_desktop_choice_names_and_spoken_changes(self):
        for file, ids in {
            "sheetquick.rs": ("attach-{name}", "cancel-files", "quick-other-account", "quick-target",
                              "hb-start", "hb-more"),
            "voice/mod.rs": ("call-target", "call-pick", "call-count", "voice-clear-copy", "voice-mute", "voice-close"),
            "settings.rs": ("voice-helper",),
            "settings_projects.rs": ("project-{revision}-{index}",),
            "waiting.rs": ("wt-open",),
            "lanes.rs": ("fo-moved-{fid1}", "fo-orig-{fid2}", "fo-both-moved-{fid3}", "fo-both-orig-{fid4}"),
            "inspector.rs": ("ins-switch-push", "ins-release"),
        }.items():
            source = (DESKTOP / file).read_text(encoding="utf-8")
            for key in ids:
                with self.subTest(file=file, control=key):
                    marker = f'"{key}"'
                    self.assertIn(marker, source)
                    button = source.split(marker, 1)[1].split(".on_click(", 1)[0]
                    self.assertIn(".aria_label(", button)
            if file not in ("inspector.rs", "settings.rs"):
                self.assertIn("ui::spoken(", source)
            if file in ("settings.rs", "settings_projects.rs"):
                self.assertIn("Role::CheckBox", source)
                self.assertIn(".aria_toggled(", source)
        helper = (DESKTOP / "ui.rs").read_text(encoding="utf-8").split("pub fn spoken(", 1)[1][:600]
        self.assertIn("Role::Status", helper)
        self.assertIn("Live::Polite", helper)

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

    def test_install_choices_and_sub_chat_counts_are_announced(self):
        source = (DESKTOP / 'agents_draw.rs').read_text(encoding='utf-8')
        row = source.split('"ag-pc"', 1)[1].split('rows.push(', 1)[0]
        self.assertIn('Role::CheckBox', row)
        self.assertIn('.aria_toggled(if self.ticks.contains(&m.name)', row)
        self.assertIn('.aria_selected(sel)', row)
        self.assertIn('{line}', row)
        source = (DESKTOP / 'sublist.rs').read_text(encoding='utf-8')
        link = source.split('"ins-subs"', 1)[1].split('.on_click(', 1)[0]
        self.assertIn('{summary}', link)
        self.assertIn('ui::line(summary)', link)

    def test_every_desktop_control_has_a_name(self):
        bad = []
        for name in AUDITED:
            source = (DESKTOP / name).read_text(encoding='utf-8')
            for pos in _missing_names(source):
                line = source.count('\n', 0, pos) + 1
                bad.append(f'{name}:{line}: {source[pos:].splitlines()[0]}')
        self.assertEqual(bad, [], 'Missing control names:\n' + '\n'.join(bad))

    def test_labels_belong_to_the_control(self):
        for source in (
            'ui::icon_btn(t, id, "plus", 24.).child(div().aria_label("Other"))',
            'ui::icon_btn(t, id, "x", 24.).control_name(" ")',
            'ui::switch(t, id, true, false); div().aria_label("Next")',
            'ui::line_btn(t, id, 30.).child(ui::icon("x", 12., ink)).on_click(close)',
            'ui::primary_btn(t, id, 30.).aria_label(" ").on_click(send)',
            'ui::seg_btn(t, id, on, false).on_click(select)',
            'ui::line_btn(t, id, 30.).child(ui::icon("x", 12., ink)).on_mouse_up(button, close)',
            'div().id("thing").on_click(handle) // .aria_label("Comment")',
            'ui::focusable(div().id(id), t).role(Role::Button)',
            'InputState::new(window, cx)',
            'gpui_base::input::InputState::new(window, cx).placeholder(String::new())',
            'crate::ui::icon_btn(t, id, "plus", 24.)',
            'div().id("stop").tab_index(0).on_key_down(choose)',
            'div().id("stop").aria_label("".into()).on_click(choose)',
            'ui::icon_btn(t, id, "close", 20.).aria_label(" ".to_owned())',
            'TextareaState::new(window, cx).placeholder(" ")',
            'ui::ghost(t, ("up", i), None, Some("back")).on_click(go)',
            'ui::ghost(t, id, Some(" "), Some("back")).on_click(go)',
        ):
            self.assertEqual(list(_missing_names(source)), [0], source)
        for source in (
            'ui::icon_btn(t, id, "x", 24.)' + '\n' * 15 + '.aria_label("Close")',
            'ui::line_btn(t, id, 30.).child("Open").on_click(open)',
            'ui::ghost(t, ("up", i), Some("Back, one level"), Some("back")).on_click(go)',
            'div().id(id).aria_label(format!("Open ({title})")).on_click(open)',
        ):
            self.assertEqual(list(_missing_names(source)), [], source)

    def test_chat_modes_and_status_are_named_even_in_a_narrow_window(self):
        term = (DESKTOP / 'term/mod.rs').read_text(encoding='utf-8')
        modes = term.split('fn view_buttons(', 1)[1].split('fn chat_wait(', 1)[0]
        for token in ('Role::TabList', 'Role::Tab)', '.aria_label(label)', '.aria_selected(selected)',
                      'button("Chat", true)', 'button("Terminal", false)'):
            self.assertIn(token, modes)
        page = (DESKTOP / 'chatpage.rs').read_text(encoding='utf-8')
        self.assertIn('ui::spoken("chat-status"', page)
        self.assertIn('.aria_label("Review changes and compare pictures")', page)

    def test_keyboard_navigation_reaches_chat_and_new_chat_controls(self):
        view = (DESKTOP / 'view.rs').read_text(encoding='utf-8')
        for context, file in [("HarborBox", "sheetquick.rs"), ("TalkPanel", "voice/mod.rs"), ("CopyChoice", "lanes.rs")]:
            source = (DESKTOP / file).read_text(encoding="utf-8")
            self.assertIn(f'.key_context("{context}")', source)
            for key, action in (("tab", "FocusNext"), ("shift-tab", "FocusPrev")):
                self.assertIn(f'KeyBinding::new("{key}", {action}, Some("{context}"))', view)
        for context, file in [('ChatPage', 'chatpage.rs'), ('NewSheet', 'sheet.rs')]:
            source = (DESKTOP / file).read_text(encoding='utf-8')
            self.assertIn(f'.key_context("{context}")', source)
            for key, action in [('tab', 'FocusNext'), ('shift-tab', 'FocusPrev')]:
                for scope in (context, context + ' > Input'):
                    self.assertIn(f'KeyBinding::new("{key}", {action}, Some("{scope}"))', view)
                self.assertIn(f'&crate::view::{action}', source)
        terminal = (DESKTOP / 'term/mod.rs').read_text(encoding='utf-8')
        self.assertIn('KeyBinding::new("tab", NoAction, t)', terminal)
        self.assertIn('KeyBinding::new("ctrl-f6", crate::view::FocusNext, t)', terminal)

    def test_text_size_reaches_the_main_tasks(self):
        for file in AUDITED:
            source = (DESKTOP / file).read_text(encoding='utf-8')
            self.assertNotRegex(source, r'\.(?:text_size|line_height)\s*\(\s*px\s*\(', str(file))
        ui = (DESKTOP / 'ui.rs').read_text(encoding='utf-8')
        for button in ('line_btn', 'primary_btn'):
            body = ui.split('pub fn ' + button + '(', 1)[1].split('\n}', 1)[0]
            self.assertIn('.h(font(h))', body)
        for file in ('settings', 'view', 'detached'):
            source = (DESKTOP / (file + '.rs')).read_text(encoding='utf-8')
            self.assertIn('window.set_rem_size(px(16. * ui::text_scale(', source)

    def test_detached_terminal_uses_the_saved_scale(self):
        place = (DESKTOP / 'place.rs').read_text(encoding='utf-8')
        self.assertIn('window.set_rem_size(px(16. * self.scale))', place)
        self.assertIn('this.scale = scale', place)
        view = (DESKTOP / 'view.rs').read_text(encoding='utf-8')
        for key, action in [('ctrl-f6', 'FocusNext'), ('ctrl-shift-f6', 'FocusPrev')]:
            self.assertIn(f'KeyBinding::new("{key}", {action}, Some("TermWindow"))', view)
            self.assertIn(f'&crate::view::{action}', place)

    def test_focus_follows_the_tab_and_the_menu_action(self):
        chrome = (DESKTOP / 'chrome.rs').read_text(encoding='utf-8')
        for prefix in ('tab', 'all-tab', 'tab-x', 'all-tab-x'):
            self.assertIn('format!("' + prefix + '-{tab_id:?}")', chrome)
        self.assertEqual(chrome.count('this.tab_index(tab_id)'), 4)
        groups = (DESKTOP / 'tabgroups.rs').read_text(encoding='utf-8')
        self.assertIn('tm-group-{tab:?}-{id}', groups)
        menu = (DESKTOP / 'menu.rs').read_text(encoding='utf-8')
        self.assertIn('item.focus_id(key)', menu)
        view = (DESKTOP / 'view.rs').read_text(encoding='utf-8')
        self.assertIn('Board && cardMenu', view)
        self.assertIn('self.menu.as_ref().is_some_and', view)

    def test_header_and_terminal_buttons_are_keyboard_stops(self):
        for file, ids in [('chrome', ['hdr-logo', 'tab-all', 'week']), ('update', ['update-chip']),
                          ('term/mod', ['term-back', 'term-colors', 'term-flags', 'term-attach', 'term-reconnect-now'])]:
            source = (DESKTOP / (file + '.rs')).read_text(encoding='utf-8')
            for name in ids:
                self.assertIn(f'ui::focusable(div().id("{name}")', source)
                block = source.split(f'.id("{name}")', 1)[1][:300]
                self.assertIn('Role::Button', block)
                self.assertIn('aria_label', block)

    def test_card_menu_and_both_confirmation_choices_are_reachable(self):
        view = (DESKTOP / 'view.rs').read_text(encoding='utf-8')
        self.assertIn('KeyBinding::new("shift-f10", CardMenu, Some("BoardCard"))', view)
        self.assertIn('.key_context("BoardCard")', (DESKTOP / 'lanes.rs').read_text(encoding='utf-8'))
        for index, name in enumerate(('cancel', 'ok')):
            control = view.split(f'.track_focus(&self.confirm_buttons[{index}])', 1)[1]
            self.assertIn(f'.aria_label(conf.{name}.clone())', control[:150])
        self.assertIn('self.confirm_buttons.iter().any(|f| f.is_focused(window))', view)

    def test_motion_preference_covers_drawers_and_status_indicators(self):
        for file, marker in [('view', '"sheet-in"'), ('flagsui', '"flags-in"'), ('settings', '"st-srv-in-'),
                             ('term/mod', '"term-reconnect-dot"'), ('chrome', 'if l.working()'),
                             ('stop', 'let button = ui::focusable(div().id(el)')]:
            source = (DESKTOP / (file + '.rs')).read_text(encoding='utf-8')
            pos = source.index(marker)
            self.assertIn('reduce_motion()', source[pos-300:pos+120], file)

    def test_workflow_choices_are_named_focusable_and_expose_state(self):
        for name, cases in {
            "sheet": {"nw-rec-{}:{pick}": "selected", "fx-": "expanded", "fr-{}": "selected",
                      "nw-cr-": "", "nw-br-{}": "", "fr-home": "selected"},
            "lanes": {"sent-{m}": "expanded", "sent-n-": "selected", "sent-f-": "",
                      "q-hist-": "", "from-{}": "", "flags-{}": "", "q-{}": "selected"},
            "settings": {"st-season-prev": "selected", "st-m-{}": "", "st-crumb-{m2}:{to}": "", "st-dir-{m2}:{to}": ""},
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
        for _, name, args, methods in _controls(source):
            if name == 'btn' and args.startswith('&t,'):
                self.assertIn('aria_label', dict(methods))

    def test_start_reports_busy_and_unavailable_and_retry_is_an_action(self):
        sheet = (DESKTOP / 'sheet.rs').read_text(encoding='utf-8')
        controls = [(name, args, dict(chain)) for _, name, args, chain in _controls(sheet)]
        start = next(fields for name, args, fields in controls if name == 'ui::primary_btn' and '"nw-go"' in args)
        for state in ('self.sending', 'Start, unavailable', 'Schedule chat, unavailable'):
            self.assertIn(state, start['aria_label'])
        self.assertTrue(any(name == 'ui::line_btn' and '"queue-ack"' in args
                            and 'two chats' in fields['aria_label'] for name, args, fields in controls))

    def test_dialog_focus_and_names(self):
        board = (DESKTOP / 'view.rs').read_text(encoding='utf-8')
        controls = {dict(chain).get('id'): dict(chain) for _, _, _, chain in _controls(board)}
        for name in ('"busy-ask"', '"move-ask"', '"trust-ask"'):
            fields = controls[name]
            self.assertEqual(fields['role'], 'gpui::Role::Dialog')
            self.assertEqual(fields['track_focus'], '&self.question_focus')
            self.assertFalse(_empty_name(fields['aria_label']))
        self.assertIn('self.sheet_from = window.focused(cx)', board)
        self.assertIn('self.sheet_from.take()', board)
        for file, role, label in (
            ('sheet.rs', 'Dialog', 'New chat'),
            ('settings.rs', 'TabList', 'Settings pages'),
            ('chatpage.rs', 'Group', 'Chat messages and reply'),
        ):
            source = (DESKTOP / file).read_text(encoding='utf-8')
            self.assertTrue(any(dict(chain).get('role') == 'gpui::Role::' + role
                                and dict(chain).get('aria_label') == f'"{label}"'
                                for _, _, _, chain in _controls(source)), file)

    def test_talk_has_focus_and_reports_mute_and_selected_chat(self):
        voice = (DESKTOP / 'voice/mod.rs').read_text(encoding='utf-8')
        chains = [(args, dict(chain)) for _, _, args, chain in _controls(voice)]
        mute = next(fields for args, fields in chains if '"voice-mute"' in args and 'role' in fields
                    and fields['role'] == 'gpui::Role::Switch')
        self.assertEqual(mute['aria_label'], '"Mute microphone"')
        self.assertIn('c.mind.muted', mute['aria_toggled'])
        self.assertTrue(any('"call-pick"' in args and fields.get('aria_selected') == 'key == c.key'
                            for args, fields in chains))
        self.assertIn('window.focus(&previous, cx)', voice)
        for file in ('view.rs', 'place.rs'):
            self.assertIn('sync_focus(window, cx)', (DESKTOP / file).read_text(encoding='utf-8'))

    def test_update_chip_has_a_button_role_and_live_label(self):
        chip = (DESKTOP / 'update.rs').read_text(encoding='utf-8').split('.id("update-chip")')[1].split('.on_click')[0]
        self.assertIn('Role::Button', chip)
        self.assertIn('.aria_label(label.clone())', chip)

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
