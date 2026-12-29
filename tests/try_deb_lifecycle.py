"""Run with two trusted release packages in a disposable Debian or Ubuntu container.

python3 tests/try_deb_lifecycle.py previous.deb current.deb
Use the native architecture. No scripts, system database, network or desktop session.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class PackageLifecycle(unittest.TestCase):
    def test_install_upgrade_and_purge(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'root'
            db = root / 'var/lib/dpkg'
            (db / 'updates').mkdir(parents=True)
            (db / 'info').mkdir()
            (db / 'status').touch()
            (db / 'available').touch()
            env = dict(HOME=tmp, PATH='/usr/bin:/bin', LC_ALL='C')

            def run(*args):
                return subprocess.check_output(args, env=env, cwd=tmp, text=True, timeout=90).strip()

            def manage(*args):
                # The scratch root contains no dependency database or system packages.
                return run('dpkg', '--root=' + str(root), '--admindir=' + str(db),
                           '--log=' + tmp + '/dpkg.log', '--force-not-root', '--force-depends',
                           '--no-triggers', *args)

            arch = run('dpkg', '--print-architecture')
            self.assertIn(arch, ('amd64', 'arm64'))
            previous = None
            menu = root / 'usr/share/applications'
            menu.mkdir(parents=True)
            (menu / 'other.desktop').write_bytes(b'keep')
            self.assertEqual(len(sys.argv), 3)
            for index, package in enumerate(sys.argv[1:]):
                path = Path(package).resolve(strict=True)
                self.assertEqual(run('dpkg-deb', '-f', path, 'Package'), 'switchboard')
                self.assertEqual(run('dpkg-deb', '-f', path, 'Architecture'), arch)
                version = run('dpkg-deb', '-f', path, 'Version')
                if previous:
                    run('dpkg', '--compare-versions', previous, 'lt', version)
                previous = version
                control = Path(tmp) / f'control-{index}'
                run('dpkg-deb', '-e', path, control)
                self.assertLessEqual({p.name for p in control.iterdir()}, {'control', 'md5sums'})
                manage('--install', path)
                self.assertIn('Version: ' + version + '\n', manage('--status', 'switchboard') + '\n')
                launcher = root / 'usr/bin/switchboard-app'
                self.assertEqual(launcher.resolve(), root / 'usr/lib/switchboard/Switchboard')
                self.assertTrue(os.access(launcher, os.X_OK))
                self.assertIn('Exec=switchboard-app', (menu / 'switchboard.desktop').read_text())
            manage('--purge', 'switchboard')
            left = [p for p in (root / 'usr').rglob('*') if p.is_symlink() or p.is_file()]
            self.assertEqual(left, [menu / 'other.desktop'])
            self.assertEqual(left[0].read_bytes(), b'keep')


if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit('Supply the previous and current desktop packages.')
    unittest.main(argv=sys.argv[:1])
