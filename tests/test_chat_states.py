import re
import unittest

try:
    from scripts.chat_states import ROOT, STATES, CHIP, METRICS, outputs
except (ImportError, FileNotFoundError):
    raise unittest.SkipTest('the public copy does not have this script')


class SharedStates(unittest.TestCase):
    def test_generated_sources_match(self):
        for path, body in outputs().items():
            if ROOT / "android-native" in path.parents and not (ROOT / "android-native/app").is_dir():
                continue
            if not path.exists() and ROOT / "ios" in path.parents and not (ROOT / "ios/Shared/Core").exists():
                continue
            self.assertEqual(path.read_text(encoding="utf-8"), body, str(path))
        theme = (ROOT / "native/crates/sb-desktop/src/theme.rs").read_text(encoding="utf-8")
        phone = ROOT / "ios/Shared/Core"
        if (phone / "ChatStateTokens.swift").exists():
            self.assertEqual((phone / "ChatStateTokens.swift").read_bytes(),
                             (ROOT / "scripts/ChatStateTokens.swift").read_bytes())
        if (phone / "ChatStateTokens.swift").exists():
            source = ROOT / "ios/App/V4/V4Theme.swift"
            if not source.exists():
                self.skipTest("No phone app in this checkout")
            v4 = source.read_text(encoding="utf-8")
            palette = (ROOT / "ios/Shared/Palette.swift").read_text(encoding="utf-8")
            for key in STATES:
                pair = f"dynamic(ChatStateTokens.{key}Dark, ChatStateTokens.{key}Light)"
                self.assertIn(f"static var {key}: Color {{ {pair} }}", palette)
                self.assertIn(f"static var {key}: Color {{ Palette.{key} }}", v4)
        for key, row in STATES.items():
            if len(row) == 3:
                for mode in ("LIGHT", "DARK"):
                    self.assertIn(f"{key}: c(chat_states::{key.upper()}_{mode})", theme)
            if key == "bad" or not (phone / "LiveState.swift").exists():
                continue
            case = {"need": "needs", "run": "working", "stall": "stalled"}.get(key, key)
            live = (phone / "LiveState.swift").read_text(encoding="utf-8")
            if key == "failed":  # not an activity of its own: it replaces the word of a quiet chat
                self.assertIn("turnError == nil ? word : ChatStateTokens.failed", live)
                continue
            self.assertTrue(any(f"case .{case}: word = {value}" in live
                                for value in (f'"{row[0]}"', f"ChatStateTokens.{key}")), key)

    def test_phone_terminal_and_title_share_state_colors(self):
        app = ROOT / "ios/App"
        if not app.is_dir():
            self.skipTest("No phone app in this checkout")
        terminal = (app / "Terminal/TerminalScreen.swift").read_text(encoding="utf-8")
        title = (app / "Views/ChatParts.swift").read_text(encoding="utf-8")
        self.assertIn("ChatStatus.color(for: chip.word)", terminal)
        self.assertIn("color = Self.color(for: word)", title)
        for key in ("failed", "stall", "held", "parked", "run", "need", "warm", "cold"):
            self.assertIn(f"case ChatStateTokens.{key}: V4.{key}", title)
        self.assertIn("default: V4.idle", title)

    def test_kotlin_uses_opaque_argb_and_the_same_words_and_sizes(self):
        source = outputs()[ROOT / "scripts/ChatStateTokens.kt"]
        for key, row in STATES.items():
            name = key.upper()
            colors = row if len(row) == 3 else STATES[row[1]]
            self.assertIn(f'const val {name} = "{row[0]}"', source)
            for mode, rgb in zip(("LIGHT", "DARK"), colors[1:]):
                self.assertIn(f'const val {name}_{mode} = 0xFF{rgb}L', source)
        for name, value in METRICS.items():
            self.assertIn(f'const val {name.upper()} = {value}', source)
        for name, value in CHIP.items():
            self.assertIn(f'const val CHIP_{name.upper()} = {value}', source)

    def test_shipped_android_rows_use_the_shared_words_and_both_colors(self):
        app = ROOT / "android-native/app"
        if not app.is_dir():
            self.skipTest("No Android app in this checkout")
        src = (app / "src/main/kotlin/dev/switchboard/android/ui/ChatRow.kt").read_text(encoding="utf-8")
        for case in "WAIT HELD RUN STALL WARM COLD IDLE".split():
            name = "NEED" if case == "WAIT" else case
            self.assertIn(f"SessionState.{case} -> StateWords.{name}\n", src)
            self.assertIn(f"SessionState.{case} -> Color(if (p.dark) StateWords.{name}_DARK else StateWords.{name}_LIGHT)", src)
        self.assertIn("StateWords.PARKED", src)
        self.assertIn("raw.turnError != null -> StateWords.FAILED", src)
        self.assertIn("raw.turnError != null -> failedColor(p)", src)
        self.assertIn("if (p.dark) StateWords.FAILED_DARK else StateWords.FAILED_LIGHT", src)
        self.assertIn("val chip = item.displayChip(st, parked)", src)
        self.assertIn("val color = item.displayColor(p, st, parked)", src)
        header = (app / "src/main/kotlin/dev/switchboard/android/chat/ChatPage.kt").read_text(encoding="utf-8")
        self.assertIn("StateWords.GAP.dp", src)
        self.assertIn("ChatStateTokens.GAP.dp", header)
        self.assertIn("ChatStateTokens.BODY.sp", header)
        self.assertIn("it.displayChip(model.state(it), parked)", header)
        self.assertIn("item.displayColor(p, model.state(item), parked)", header)
        self.assertRegex(header, r"contentDescription = .*chip\?\.let")
        for size in CHIP:
            self.assertIn("StateWords.CHIP_" + size.upper(), src)
        for view in ("SessionRow", "SessionDetail", "Common"):
            page = (app / f"src/main/kotlin/dev/switchboard/android/ui/{view}.kt").read_text(encoding="utf-8")
            self.assertNotRegex(page, r"\b(?:st|state)\.tone\.color")
            if view != "Common":
                self.assertIn(".stateText(", page)

    def test_chat_layout_uses_shared_metrics(self):
        desktop = ROOT / "native/crates/sb-desktop/src"
        for file in ("settings", "sheet", "chatpage", "view", "sublist", "files"):
            code = (desktop / f"{file}.rs").read_text(encoding="utf-8")
            self.assertNotIn(".gap(px(8.))", code)
            self.assertNotIn("ui::font(14.)", code)
        phone = ROOT / "ios/App"
        if phone.exists():
            for file in ("V4Entries", "V4ChatPage", "V4Home"):
                self.assertIn("ChatStateTokens.gap", (phone / f"V4/{file}.swift").read_text(encoding="utf-8"))
            self.assertIn("ChatStateTokens.body", (phone / "V4/V4Entries.swift").read_text(encoding="utf-8"))
            self.assertIn("case .bad: V4.removed", (phone / "Accounts/AccountMeter.swift").read_text(encoding="utf-8"))

    def test_phone_board_uses_the_current_state_palette(self):
        app = ROOT / "ios/App"
        if not (app / "RootView.swift").exists():
            self.skipTest("No phone app in this checkout")
        self.assertIn("V4Root(", (app / "RootView.swift").read_text(encoding="utf-8"))
        board = (app / "Views/BoardStyle.swift").read_text(encoding="utf-8")
        for state in ("run", "wait", "held", "warm", "cold", "stall", "idle", "parked"):
            color = "need" if state == "wait" else state
            self.assertIn(f"case .{state}: V4.{color}", board)
        self.assertNotIn("BoardLook", board)

    def test_phone_state_mapping(self):
        source = ROOT / "ios/App/V4/V4Theme.swift"
        if not source.exists():
            self.skipTest("No phone sources in this checkout")
        for case, token in (("stalled", "stall"), ("parked", "parked"), ("idle", "idle")):
            self.assertIn(f"case .{case}: {token}", source.read_text(encoding="utf-8"))

    @staticmethod
    def luminance(rgb):
        def linear(x):
            return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4
        return sum(w * linear(x / 255) for x, w in zip(bytes.fromhex(rgb), (0.2126, 0.7152, 0.0722)))

    def test_desktop_words_and_state_contrast_in_both_appearances(self):
        model = (ROOT / "native/crates/sb-core/src/model.rs").read_text(encoding="utf-8")
        for key in STATES:
            if key != "bad":
                self.assertIn("chat_states::" + key.upper(), model)
        desktop = (ROOT / "native/crates/sb-desktop/src/theme.rs").read_text(encoding="utf-8")
        surfaces = {"desktop": re.findall(r"(?m)^ +(?:bg|panel|chip_bg): c\(0x([0-9A-Fa-f]{6})\)", desktop)}
        app = ROOT / "android-native/app"
        if app.is_dir():
            theme = (app / "src/main/kotlin/dev/switchboard/android/ui/theme/Theme.kt").read_text(encoding="utf-8")
            surfaces["Android"] = re.findall(r"\b(?:bg|panel|paper) = Color\(0xFF([0-9A-Fa-f]{6})\)", theme)
            row_src = (app / "src/main/kotlin/dev/switchboard/android/ui/ChatRow.kt").read_text(encoding="utf-8")
            tint = re.search(r"background\(color.copy\(alpha = ([0-9.]+)f\)", row_src)
            self.assertIsNotNone(tint)
            alpha = float(tint[1])
        for client, cards in surfaces.items():
            self.assertEqual(len(cards), 6, client)
            for index, background in enumerate(cards):  # dark, then light
                for key, row in STATES.items():
                    colors = row if len(row) == 3 else STATES[row[1]]
                    fg = colors[2 if index < 3 else 1]
                    lo, hi = sorted(map(self.luminance, (background, fg)))
                    self.assertGreaterEqual((hi + .05) / (lo + .05), 4.5, (client, background, key))
                    if client == "Android":
                        chip = bytes(round(b * (1 - alpha) + f * alpha)
                                     for b, f in zip(bytes.fromhex(background), bytes.fromhex(fg)))
                        lo, hi = sorted(map(self.luminance, (chip.hex(), fg)))
                        self.assertGreaterEqual((hi + .05) / (lo + .05), 4.5, ("chip", background, key))

    def test_state_text_on_all_phone_cards(self):
        luminance = self.luminance

        source = ROOT / "ios/Shared/Core/PhoneTheme.swift"
        if not source.exists():
            self.skipTest("No phone sources in this checkout")
        cases = re.findall(r"case \(\.(\w+), (true|false)\):\s+Colors\(dark: dark, bg: 0x(\w+), card: 0x(\w+)",
                           source.read_text(encoding="utf-8"))
        self.assertGreaterEqual(len(cases), 46)
        for name, dark, bg, card in cases:
            for key, row in STATES.items():
                values = row if len(row) == 3 else STATES[row[1]]
                for surface in (bg, card):
                    lo, hi = sorted(map(luminance, (surface, values[2 if dark == "true" else 1])))
                    self.assertGreaterEqual((hi + .05) / (lo + .05), 4.5, (name, dark, key))
