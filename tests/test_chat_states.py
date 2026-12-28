import re
import unittest

try:
    from scripts.chat_states import ROOT, STATES, outputs
except ImportError:
    raise unittest.SkipTest('the public copy does not have this script')


class SharedStates(unittest.TestCase):
    def test_generated_sources_match(self):
        for path, body in outputs().items():
            self.assertEqual(path.read_text(encoding="utf-8"), body, str(path))
        theme = (ROOT / "native/crates/sb-desktop/src/theme.rs").read_text(encoding="utf-8")
        phone = ROOT / "ios/Shared/Core"
        if (phone / "ChatStateTokens.swift").exists():
            self.assertEqual((phone / "ChatStateTokens.swift").read_bytes(),
                             (ROOT / "scripts/ChatStateTokens.swift").read_bytes())
        if (phone / "ChatStateTokens.swift").exists():
            v4 = (ROOT / "ios/App/V4/V4Theme.swift").read_text(encoding="utf-8")
            for key in STATES:
                pair = f"pair(ChatStateTokens.{key}Light, ChatStateTokens.{key}Dark)"
                self.assertIn(f"static var {key}: Color {{ {pair} }}", v4)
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

    def test_phone_state_mapping(self):
        source = ROOT / "ios/App/V4/V4Theme.swift"
        if not source.exists():
            self.skipTest("No phone sources in this checkout")
        for case, token in (("stalled", "stall"), ("parked", "parked"), ("idle", "idle")):
            self.assertIn(f"case .{case}: {token}", source.read_text())

    def test_state_text_on_all_phone_cards(self):
        def luminance(rgb):
            def linear(x):
                return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4
            return sum(w * linear(x / 255) for x, w in zip(bytes.fromhex(rgb), (0.2126, 0.7152, 0.0722)))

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
