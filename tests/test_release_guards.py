"""Checks on the release inputs. No installer runs here."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


def source(path):
    return (ROOT / path).read_text(encoding='utf-8')


@unittest.skipUnless(shutil.which('bash'), 'Bash required')
class ReleaseRetries(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)

    def shell(self, script):
        return subprocess.run(['bash', '-euc', """
W=. LOGS=. DRY=0 V=1.2.3
stop() { exit 1; }
sha() { cat "$1"; }
""" + script], cwd=self.work, capture_output=True, text=True)

    def test_missing_windows_receipt_stops_the_build(self):
        receipt = self.work / 'dist/Switchboard-windows.zip.build'
        receipt.parent.mkdir()
        receipt.write_text('old')
        script = source('native/scripts/build-windows.sh')
        copy = script.split(' dist/Switchboard-windows.zip\n', 1)[1].split('scp -q "$H:$D/dist/switchboard-node.exe"', 1)[0]
        result = self.shell('H=host D=dir\nscp() { return 42; }\n' + copy)
        self.assertEqual(result.returncode, 42, result.stderr)
        self.assertFalse(receipt.exists())

    def release(self, name='release.sh'):
        path = ROOT / 'scripts/agents/release' / name
        if not path.exists():
            self.skipTest('private release script absent')
        return path.read_text(encoding='utf-8')

    def test_retry_certifies_only_the_manifest_it_started_with(self):
        script = self.release()
        start = script.rsplit('mkdir -p "$W" "$LOGS"\n', 1)[1].split('again=(', 1)[0]
        passed = script[script.index('passed() {'):script.index('# A script of ours')]
        for step in ('check', 'try', 'symbols', 'updates', 'rehearse'):
            with self.subTest(step=step):
                stamp = self.work / ('passed-' + step)
                begin = passed + 'STEP=' + step + '\necho old > release.sha256\n' + start
                ok = self.shell(begin + 'passed "$STEP"')
                self.assertEqual(ok.returncode, 0, ok.stderr)
                self.assertEqual(stamp.read_text(), 'old\n')
                changed = self.shell(begin + 'echo new > release.sha256\npassed "$STEP"')
                self.assertEqual(changed.returncode, 1, changed.stderr)
                self.assertFalse(stamp.exists())
        self.assertLess(script.index('bash -n "$W/update-mac.sh"'), script.index('passed updates'))
        self.assertLess(script.index('cat "$W/passed-updates"'), script.index('  run scp -q "$OUT/switchboard-node.exe"'))

    def test_longer_version_does_not_pass_platform_checks(self):
        script = self.release()
        windows = next(line for line in script.splitlines() if 'a Windows file has another version' in line)
        linux = next(line for line in script.splitlines() if 'the Linux app has another version' in line)
        mac = self.release('on-mac.sh').split('for a in "Switchboard"', 1)[0].split('version() {', 1)[1]
        helpers = self.release('on-linux.sh').split('for b in switchboard-node-linux', 1)[1].split('export HOME=', 1)[0]
        for version, expected in [('1.2.3', 0), ('1.2.30', 1)]:
            for setup, node in [(version, '1.2.3'), ('1.2.3', version)]:
                (self.work / 'try-windows.log').write_text(f'{setup}\nswitchboard-node {node}\n')
                self.assertEqual(self.shell(windows).returncode, expected)
            (self.work / 'try-app.log').write_text('Switchboard ' + version + '\n')
            self.assertEqual(self.shell(linux).returncode, expected)
            stub = 'no() { exit 1; }\nfake() { echo "Switchboard ' + version + '"; }\n'
            self.assertEqual(self.shell(stub + 'version() {' + mac + 'version fake').returncode, expected)
            stub += 'helper() { echo "${b%-linux} ' + version + '"; }\n'
            self.assertEqual(self.shell(stub + 'for b in switchboard-node-linux' +
                                        helpers.replace('/p/$b --version', 'helper --version')).returncode, expected)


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
