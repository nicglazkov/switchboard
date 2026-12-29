"""Checks on the release inputs. No installer runs here."""
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


def source(path):
    return (ROOT / path).read_text(encoding='utf-8')


class ReleaseInputs(unittest.TestCase):
    def test_three_main_pushes_have_distinct_workflow_groups(self):
        workflow = ROOT / '.github/workflows/ci.yml'
        if not workflow.is_file():
            self.skipTest('the workflow is absent from this copy')
        block = workflow.read_text(encoding='utf-8').split('\nconcurrency:\n', 1)[1].split('\njobs:', 1)[0]
        group = next(line.strip() for line in block.splitlines() if line.strip().startswith('group:'))
        branch = 'refs/heads/main'
        per_run = "${{ github.ref == 'refs/heads/main' && github.run_id || 'latest' }}"
        groups = {group.replace('${{ github.ref }}', branch).replace(per_run, str(i)) for i in range(3)}
        self.assertEqual(len(groups), 3)
        self.assertIn("cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}", block)

    def test_python_staging_is_cleaned_even_when_download_or_copy_fails(self):
        for system in ('linux', 'mac'):
            script = (ROOT / f'native/scripts/build-{system}.sh').read_text(encoding='utf-8')
            trap = script.index("""trap 'rm -rf "${PYTMP:?}"' EXIT""")
            self.assertLess(script.index('PYTMP=$(mktemp -d)'), trap)
            self.assertLess(trap, script.index('bash ../scripts/install/fetch-python.sh'))
            self.assertLess(script.index('rsync -a --delete "$PYTMP/'), script.index('trap - EXIT'))


    def test_windows_python_swap_cannot_nest_or_discard_the_old_directory(self):
        script = source('scripts/install/install-agent.ps1').split('function OwnPython(')[1].split('function PinOf')[0]
        self.assertIn('[guid]::NewGuid()', script)
        self.assertNotIn('$OwnPy.old', script)
        swap = script.index('[IO.Directory]::Move($new, $OwnPy)')
        self.assertLess(script.index('PyRuns (Join-Path $new'), swap)
        self.assertLess(swap, script.index('Remove-Item -LiteralPath $previous'))
        self.assertIn('[IO.Directory]::Move($previous, $OwnPy)', script.split('finally {')[1])

    @unittest.skipUnless((ROOT / 'scripts/agents/release/update-windows.ps1').is_file(),
                         'private release script is absent from this export')
    def test_windows_update_uses_the_checked_python_and_verified_copy(self):
        script = source('scripts/agents/release/update-windows.ps1')
        check = script.index('runpy.run_path')
        self.assertLess(script.index(r'LOCALAPPDATA\Switchboard\python\python.exe'), check)
        self.assertLess(check, script.index('Start-Process'))
        replace = script.index('[IO.File]::Replace')
        self.assertLess(script.index('Get-FileHash -LiteralPath $stage'), replace)
        self.assertLess(replace, script.index('& $py $dest install'))
        self.assertIn('finally { Remove-Item -LiteralPath $stage', script)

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
        self.assertLess(script.index('trap cleanup EXIT'), script.index('ditto '))

    @unittest.skipUnless((ROOT / 'scripts/agents/release/update-mac.sh').is_file(),
                         'private release script is absent from this export')
    def test_mac_update_owns_its_stage_and_restores_before_cleanup(self):
        script = source('scripts/agents/release/update-mac.sh')
        self.assertLess(script.index('mkdir "$DIR/.switchboard-updating"'), script.index('mv -f "$helper"'))
        self.assertIn('rmdir "$updating"', script)
        self.assertIn("trap 'exit 1' HUP INT TERM", script)
        self.assertLess(script.index('open "$APP"'), script.index('rm -rf "$stage/previous"'))
        self.assertNotIn('$APP.old', script)
        self.assertNotIn('$APP.new', script)
        self.assertIn('mktemp -d "$DIR/', script)
        self.assertIn('mv "$stage/previous" "$APP"', script)
        self.assertNotIn('rm -rf "$stage"', script)
        self.assertLess(script.index('mv "$stage/new" "$APP"'), script.index('rm -rf "$stage/previous"'))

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
            self.assertRegex(body, r'\.(aria_label|control_name)\(', name)
