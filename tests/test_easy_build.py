"""native/scripts/remote/easy.sh, which keeps builds on the build Mac out of the way of whoever uses it. sysctl and pgrep
are stand-ins, and no build runs."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / 'native' / 'scripts'
SYSCTL = '''#!/bin/sh
case "$2" in
  hw.ncpu) echo "$CORES" ;;
  vm.loadavg) echo x >> "$D/looks"; [ -s "$D/loads" ] || { echo "{ 1.00 1.00 1.00 }"; exit; }
    echo "{ $(head -1 "$D/loads") 30.00 30.00 }"; sed 1d "$D/loads" > "$D/rest"; mv "$D/rest" "$D/loads" ;;
esac
'''
PGREP = '''#!/bin/sh
echo "$*" >> "$D/asked"; [ -f "$D/building" ] && rm "$D/building"
'''


@unittest.skipIf(os.name == 'nt' or not shutil.which('bash'), 'needs bash')
class EasyBuildTest(unittest.TestCase):
    WAITED = 'easy: waiting for the build Mac, %s\neasy: the build Mac is free, going on\nbuilt\n'

    def run_it(self, does, loads=(), building=False, cores=10, **env):
        with tempfile.TemporaryDirectory() as d:
            for name, text in (('sysctl', SYSCTL), ('pgrep', PGREP)):
                (Path(d) / name).write_text(text)
                (Path(d) / name).chmod(0o755)
            (Path(d) / 'loads').write_text(''.join(x + '\n' for x in loads))
            if building:
                (Path(d) / 'building').write_text('')
            r = subprocess.run(['bash', '-c', f'set -euo pipefail; . scripts/remote/easy.sh; {does}'], cwd=ROOT / 'native',
                               capture_output=True, text=True, timeout=60,
                               env={'PATH': f'{d}:{os.environ["PATH"]}', 'D': d, 'CORES': str(cores), 'SB_EASY_SLEEP': '0', 'SB_MAC_EASY_UNTIL': '99999999999', **env})
            looks = Path(d) / 'looks'
            self.looks = len(looks.read_text()) // 2 if looks.exists() else 0
            return r

    def test_the_lowest_priority_and_half_of_the_cores(self):
        for cores, half in ((10, '5'), (1, '1')):
            r = self.run_it('easy; bash -c \'echo "jobs $CARGO_BUILD_JOBS"; ps -o ni= -p $$\'', cores=cores)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn(f'jobs {half}\n', r.stdout)
            self.assertEqual(r.stdout.split()[-1], '19')

    def test_it_starts_at_once_when_the_mac_is_free(self):
        r = self.run_it('easy_wait; echo built', loads=['15.00'])
        self.assertEqual((r.returncode, r.stdout), (0, 'built\n'), r.stderr)

    def test_it_waits_for_the_load(self):
        r = self.run_it('easy_wait; echo built', loads=['31.20', '15.01', '14.90'])
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, self.WAITED % 'its load is 31.20, over 15')
        self.assertEqual(self.looks, 3)

    def test_it_waits_for_another_build(self):
        r = self.run_it('easy_wait; echo built', building=True)
        self.assertEqual(r.stdout, self.WAITED % 'something else is building there', r.stderr)

    def test_it_gives_up_and_nothing_is_built(self):
        r = self.run_it('easy_wait; easy_wait; echo built', loads=['14.00', '31.20'], SB_MAC_EASY_UNTIL='1')
        self.assertEqual((r.returncode, r.stdout), (1, ''))
        self.assertIn('stayed busy for too long (its load is 31.20', r.stderr)
        self.assertEqual(self.looks, 2)  # (the limit is only for waiting: a free Mac builds after it too)

    def test_one_limit_for_every_build(self):
        r = self.run_it('easy; echo "$SB_MAC_EASY_UNTIL $(date +%s)"; bash -c \'. scripts/remote/easy.sh; sleep 1; easy; echo $SB_MAC_EASY_UNTIL\'', SB_MAC_EASY_UNTIL='')
        self.assertEqual(r.returncode, 0, r.stderr)
        until, now = map(int, r.stdout.splitlines()[1].split())
        self.assertAlmostEqual(until - now, 4 * 3600, delta=5)
        self.assertEqual(int(r.stdout.splitlines()[-1]), until)
        self.assertIn("SB_MAC_EASY_UNTIL='77'", self.send('build-mac.sh', '', SB_MAC_EASY_UNTIL='77'))
        self.assertIn('SB_MAC_EASY_UNTIL=77', self.send('build-dmg.sh', '', SB_MAC_EASY_UNTIL='77'))

    def test_a_load_nobody_knows_is_not_a_free_mac(self):
        r = self.run_it('easy_wait; echo built', loads=['nothing'])
        self.assertEqual((r.returncode, r.stdout), (1, ''))
        self.assertIn("sysctl didn't say what the load is", r.stderr)
        r = self.run_it('easy; echo built', cores='')
        self.assertEqual((r.returncode, r.stdout), (1, ''))
        self.assertIn("sysctl didn't say how many cores", r.stderr)
        r = self.run_it('PATH=/nowhere; easy; echo built')
        self.assertEqual((r.returncode, r.stdout), (1, ''))
        self.assertIn("sysctl isn't there (PATH is /nowhere)", r.stderr)
        self.assertNotIn('syntax', r.stderr)

    def test_0_turns_it_off(self):
        r = self.run_it('easy; easy_wait; echo "jobs ${CARGO_BUILD_JOBS:-all}"', loads=['31.20'], building=True, SB_MAC_EASY='0')
        self.assertEqual((r.returncode, r.stdout), (0, 'jobs all\n'), r.stderr)

    def test_every_build_on_the_mac_waits(self):
        for name in ('mac-build.sh', 'mac-dmg.sh'):
            lines = (SCRIPTS / 'remote' / name).read_text().splitlines()
            for i, line in enumerate(lines):
                if line.startswith('cargo build'):
                    self.assertIn('easy_wait', lines[i - 2:i], f'{name}, line {i + 1}')

    def test_the_setting_gets_to_the_mac(self):
        for text in ('', 'SB_MAC_EASY=0\n'):
            r = self.send('build-mac.sh', text)
            self.assertIn(f'SB_MAC_EASY={"0" if text else "1"} ', r)
            self.assertIn(f'SB_MAC_EASY={"0" if text else "1"} ', self.send('mac-shots.sh', text))
        self.assertIn('SB_MAC_EASY=0', self.send('build-dmg.sh', 'SB_MAC_EASY=0\n'))

    def test_failed_dmg_python_fetch_removes_staging(self):
        with tempfile.TemporaryDirectory() as scratch:
            calls = self.send('build-dmg.sh', '', SB_KIT_PYTHON='1', TMPDIR=scratch)
            self.assertIn('fetch failed', calls)
            self.assertEqual(list(Path(scratch).iterdir()), [])

    def send(self, script, hosts, **env):
        """What the script asks the build Mac to run, with ssh, scp and rsync stood in for."""
        with tempfile.TemporaryDirectory() as d:
            bin = Path(d) / 'bin'
            bin.mkdir()
            for name in ('ssh', 'scp', 'rsync'):
                (bin / name).write_text('#!/bin/sh\necho "$*" >> "$D/said"\n')
                (bin / name).chmod(0o755)
            if env.get('SB_KIT_PYTHON') == '1':
                fetch = Path(d) / 'scripts/install/fetch-python.sh'
                fetch.parent.mkdir(parents=True)
                fetch.write_text('touch "$1/partial"\necho "fetch failed" >> "$D/said"\nexit 1\n')
            shutil.copytree(SCRIPTS, Path(d) / 'native/scripts')
            shutil.copy(ROOT / 'native/Cargo.toml', Path(d) / 'native')
            (Path(d) / 'hosts.env').write_text('SB_MAC_BUILD_HOST=you@192.0.2.11\n' + hosts)
            subprocess.run(['bash', str(Path(d) / 'native/scripts' / script), f'{d}/out'], capture_output=True, stdin=subprocess.DEVNULL, timeout=60,
                           env={'PATH': f'{bin}:{os.environ["PATH"]}', 'HOME': d, 'D': d, 'SWITCHBOARD_BUILD_HOSTS': f'{d}/hosts.env', **env})
            return (Path(d) / 'said').read_text()


if __name__ == '__main__':
    unittest.main()
