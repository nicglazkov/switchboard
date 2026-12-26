"""What a release built is kept on the build computer and signed later only if it is still the same
(native/scripts/remote/built-list.sh for Mac, built-list.ps1 for Windows). SB_PWSH names a PowerShell 7 for the second."""
import os, shutil, subprocess, unittest
from pathlib import Path
from tempfile import mkdtemp

REMOTE = Path(__file__).resolve().parents[1] / 'native' / 'scripts' / 'remote'
PWSH = os.environ.get('SB_PWSH') or shutil.which('pwsh')


class BuiltListTest(unittest.TestCase):
    def setUp(self):
        self.dist = Path(os.path.realpath(mkdtemp())) / 'dist'
        self.addCleanup(shutil.rmtree, self.dist.parent)
        self.dist.mkdir()

    def approve(self):
        """The list comes back with the build, and goes there again when it is time to sign."""
        shutil.copy(self.dist / 'unsigned.sha256', self.dist / 'approved.sha256')

    @unittest.skipUnless(os.name != 'nt' and shutil.which('shasum'), 'the Mac half: needs bash and shasum')
    def test_the_mac_signs_only_what_was_built(self):
        def sh(what):
            return subprocess.run(['bash', '-euc', f'. "$0"; {what}', str(REMOTE / 'built-list.sh')], cwd=self.dist.parent,
                                  capture_output=True, text=True)
        app = self.dist / 'A b.app'
        (app / 'Contents').mkdir(parents=True)
        (app / 'Contents' / 'prog').write_text('built')
        (app / 'link').symlink_to('Contents/prog')
        (self.dist / 'node').write_text('node')
        r = sh("save_built dist 'A b.app' node")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('SB_BUILT_GONE', sh('take_built dist').stderr)  # nothing says that it was approved
        self.approve()
        (app / 'Contents' / 'prog').write_text('signed')
        (app / 'Contents' / 'signature').write_text('x')
        r = sh('take_built dist')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((app / 'Contents' / 'prog').read_text(), 'built')
        self.assertFalse((app / 'Contents' / 'signature').exists())
        self.assertTrue((app / 'link').is_symlink())
        kept = self.dist / 'unsigned'
        for change in (lambda: (kept / 'node').write_text('other'), lambda: (kept / 'more').write_text('x'), lambda: shutil.rmtree(kept)):
            sh("save_built dist 'A b.app' node")
            self.approve()
            change()
            r = sh('take_built dist')
            self.assertEqual(r.returncode, 1)
            self.assertIn('SB_BUILT_GONE', r.stderr)

    @unittest.skipUnless(PWSH, 'needs PowerShell 7 (SB_PWSH names one)')
    def test_windows_signs_only_what_was_built(self):
        rel = self.dist.parent / 'release'
        rel.mkdir()

        def ps(what):
            r = subprocess.run([PWSH, '-NoProfile', '-Command', f". '{REMOTE / 'built-list.ps1'}'; $n = 'a.exe', 'b.exe'; {what}"],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            return r.stdout.strip()
        save, take = f"Save-Built '{rel}' '{self.dist}' $n", f"Restore-Built '{self.dist}' '{rel}' $n"
        for n in 'ab':
            (rel / f'{n}.exe').write_text(n)
        ps(save)
        self.assertEqual(ps(take), 'False')
        self.approve()
        (rel / 'a.exe').write_text('signed')
        self.assertEqual(ps(take), 'True')
        self.assertEqual((rel / 'a.exe').read_text(), 'a')
        (self.dist / 'unsigned' / 'b.exe').write_text('other')
        (rel / 'a.exe').write_text('signed')
        self.assertEqual(ps(take), 'False')
        self.assertEqual((rel / 'a.exe').read_text(), 'signed')

    @unittest.skipUnless(PWSH, 'needs PowerShell 7 (SB_PWSH names one)')
    def test_a_certificate_a_killed_signing_left_is_removed_at_the_next_start(self):
        left = self.dist / 'left-certs'
        # (Linux has no certificate drive, so what would be removed is only written down)
        script = (f". '{REMOTE / 'left-certs.ps1'}'; function Remove-Item($LiteralPath, [switch]$DeleteKey) {{ \"$LiteralPath $DeleteKey\" }}; "
                  f"Save-LeftCerts '{left}' @('AB12', 'CD34'); Clear-LeftCerts '{left}'; 'again'; Clear-LeftCerts '{left}'")
        r = subprocess.run([PWSH, '-NoProfile', '-Command', script], capture_output=True, text=True)
        self.assertEqual(r.stdout.split('\n')[:-1], [r'Cert:\CurrentUser\My\AB12 True', r'Cert:\CurrentUser\My\CD34 True', 'again'], r.stderr)
        self.assertFalse(left.exists())

    @unittest.skipUnless(PWSH, 'needs PowerShell 7 (SB_PWSH names one)')
    def test_a_certificate_that_could_not_be_removed_stays_on_the_list(self):
        left = self.dist / 'left-certs'
        left.write_text('AB12\n')
        script = f". '{REMOTE / 'left-certs.ps1'}'; Save-LeftCerts '{left}' @('CD34'); Save-LeftCerts '{left}' @('CD34'); Save-LeftCerts '{left}' @()"
        r = subprocess.run([PWSH, '-NoProfile', '-Command', script], capture_output=True, text=True)
        self.assertEqual((r.returncode, left.read_text().split()), (0, ['AB12', 'CD34']), r.stderr)


if __name__ == '__main__':
    unittest.main()
