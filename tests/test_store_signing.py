import copy
from pathlib import Path
import runpy
import unittest

IOS = Path(__file__).resolve().parents[1] / "ios"
CHECK = IOS / "scripts" / "check-store.py"


@unittest.skipUnless(CHECK.is_file() and (IOS / "project.yml").is_file()
                     and (IOS / "scripts/build-device.sh").is_file(), "Needs the iPhone project")
class StoreSigning(unittest.TestCase):
    def test_signed_targets(self):
        check = runpy.run_path(str(CHECK))["check_signed"]
        app = "example.switchboard"
        rows = [(app + suffix, {
            "application-identifier": "PREFIX." + app + suffix,
            "com.apple.developer.team-identifier": "TEAM",
            "com.apple.security.application-groups": ["group." + app],
            "keychain-access-groups": ["PREFIX." + app + ".widget-link"],
            "aps-environment": "production",
        }) for suffix in ("", ".widget", ".notifications")]
        del rows[2][1]["aps-environment"]
        check(app, rows)
        with self.assertRaises(ValueError):
            check(app, rows[:2])
        for i, field, value in [(0, "aps-environment", "development"), (1, "aps-environment", None),
                                (1, "keychain-access-groups", []), (2, "get-task-allow", True),
                                (2, "com.apple.security.application-groups", []),
                                (2, "com.apple.developer.team-identifier", "OTHER")]:
            wrong = copy.deepcopy(rows)
            wrong[i][1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                check(app, wrong)

    def test_local_install_keeps_development_push(self):
        spec = (IOS / "project.yml").read_text(encoding="utf-8")
        self.assertEqual(spec.count("aps-environment: $(SB_PUSH_ENVIRONMENT)"), 2)
        self.assertIn("Release:\n      SB_PUSH_ENVIRONMENT: production", spec)
        self.assertEqual(spec.count("$(SB_PROFILE_SUFFIX)"), 3)
        self.assertIn("SB_PUSH_ENVIRONMENT=development SB_PROFILE_SUFFIX=Dev",
                      (IOS / "scripts/build-device.sh").read_text(encoding="utf-8"))
