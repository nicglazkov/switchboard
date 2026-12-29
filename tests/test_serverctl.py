"""Settings > Server (server/serverctl.py, selfupdate.py): the server's version and parts, its logs, a restart, and an
update that installs a release's kit only when it matches the SHA-256 the app read from the signed list. And the
`switchboard` command's uninstall, run for real in a throwaway home folder with stand-ins for everything it calls."""
import base64, hashlib, io, json, os, shutil, subprocess, sys, tarfile, time, unittest, urllib.error
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
sys.path.insert(0, str(ROOT / 'native' / 'scripts'))
import serverctl  # noqa: E402
import selfupdate  # noqa: E402
import publish_render  # noqa: E402
from tests.test_ed25519 import keypair, sign  # noqa: E402
from tests import test_install_server as scripts  # noqa: E402  (the home folder and the PATH of stand-ins)

SHA = 'a' * 64
SEED = b'k' * 32
KEY = base64.b64encode(keypair(SEED)[2]).decode()


def kit_bytes(version='0.8.11', extra=None):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode='w:gz') as t:
        for name, body in [('switchboard-server-kit/VERSION', f'{version} (abc1234)\n'.encode()),
                           ('switchboard-server-kit/scripts/install/install-server.sh', b'echo "== Starting"\n')] + (extra or []):
            info = tarfile.TarInfo(name)
            info.size = len(body)
            t.addfile(info, io.BytesIO(body))
    return buf.getvalue()


class VersionTest(unittest.TestCase):
    def test_the_installed_version_file_is_read(self):
        with TemporaryDirectory() as d:
            (Path(d) / 'server').mkdir()
            (Path(d) / 'VERSION').write_text('0.8.11 (abc1234)\n')
            with mock.patch.object(serverctl, 'HERE', Path(d) / 'server'):
                self.assertEqual(serverctl.version(), ('0.8.11', 'abc1234'))

    def copy(self, d, server='a = 1\n'):
        d = Path(d)
        for sub in ('server', 'agent', 'native'):
            (d / sub).mkdir(exist_ok=True)
        (d / 'server' / 'server.py').write_text(server)
        (d / 'agent' / 'sb.py').write_text('b = 2\n')
        (d / 'native' / 'Cargo.toml').write_text('[workspace.package]\nversion = "0.9.1"\n')
        return mock.patch.object(serverctl, 'HERE', d / 'server')

    def test_a_git_checkout_reads_cargo_toml(self):
        with TemporaryDirectory() as d, self.copy(d):
            (Path(d) / '.git').mkdir()
            self.assertEqual(serverctl.version(), ('0.9.1', ''))
            self.assertIsNone(serverctl.version_note())

    def test_a_copy_without_git_does_not_guess_from_cargo_toml(self):
        # #247: a copied checkout said 0.9.22 from Cargo.toml while its Python files were 0.9.23's
        with TemporaryDirectory() as d, self.copy(d):
            self.assertEqual(serverctl.version(), ('', ''))
            self.assertIn('no VERSION file', serverctl.version_note())

    def test_files_that_are_not_the_versions_own_are_said(self):
        for changed in (False, True):
            with self.subTest(changed=changed), TemporaryDirectory() as d, self.copy(d):
                (Path(d) / 'VERSION').write_text(f'0.9.1 (abc1234)\ncode {serverctl.codeprint(d)}\n')
                if changed:
                    (Path(d) / 'server' / 'server.py').write_text('a = 2\n')
                self.assertEqual(serverctl.version(), ('', '') if changed else ('0.9.1', 'abc1234'))
                self.assertEqual(serverctl.version_note(), "Its files don't match version 0.9.1, which its VERSION "
                                                           'file names.' if changed else None)

    def test_new_files_do_not_change_the_version_of_a_server_that_still_runs(self):
        with TemporaryDirectory() as d, self.copy(d):
            (Path(d) / 'VERSION').write_text(f'0.9.1\ncode {serverctl.codeprint(d)}\n')  # a release's kit has no commit id
            self.assertIsNone(serverctl.version_note())
            (Path(d) / 'VERSION').write_text('0.9.1\n')
            self.assertEqual(serverctl.version()[0], '0.9.1')
            (Path(d) / 'VERSION').write_text('0.9.2\n')
            self.assertEqual(serverctl.version()[0], '0.9.1')

    def test_versions_compare_as_numbers(self):
        self.assertLess(serverctl.vkey('0.8.9'), serverctl.vkey('0.8.10'))
        self.assertEqual(serverctl.vkey('junk'), ())


class ManageTest(unittest.TestCase):
    def setUp(self):
        self.tmp = TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def installed(self):
        """As install-server.sh leaves it: the switchboard command and a hub in ~/.local/bin."""
        bin_ = self.d / 'bin'
        bin_.mkdir()
        (bin_ / 'switchboard').write_text('#!/bin/sh\n')
        (bin_ / 'switchboard-hub').write_text('')
        return mock.patch.multiple(serverctl, sys=mock.Mock(platform='linux', executable=sys.executable), BIN=bin_, mode=mock.Mock(return_value='systemd'),
                                   update_keys=mock.Mock(return_value=[KEY]),
                                   version=mock.Mock(return_value=('0.8.10', 'abc')))

    def test_a_checkout_or_windows_says_why_it_cannot(self):
        self.assertIn('copy of the code', serverctl.why_not('checkout'))
        self.assertIn('Windows', serverctl.why_not('windows'))
        with mock.patch.object(serverctl, 'BIN', self.d):
            self.assertIn('install line', serverctl.why_not('systemd'))

    def test_an_update_starts_the_updater_apart_from_the_server(self):
        with self.installed(), mock.patch.object(serverctl, 'detach') as det, \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            r = serverctl.start_update(self.d, '0.8.11', SHA)
        self.assertEqual(r['update']['step'], 'starting')
        argv, name = det.call_args[0]
        self.assertEqual(name, 'switchboard-update')
        self.assertIn('https://github.com/acme/board/releases/download/v0.8.11/switchboard-server-kit.tar.gz', argv)
        self.assertIn(SHA, argv)
        self.assertNotIn('--no-hub', argv)
        self.assertEqual(argv[argv.index('--key') + 1], KEY)
        self.assertEqual(argv[argv.index('--list') + 1], 'https://github.com/acme/board/releases/download/v0.8.11/latest.json')
        for f in ('selfupdate.py', 'ed25519.py'):
            self.assertTrue((self.d / 'update' / f).is_file(), 'it runs from a copy')
        self.assertEqual(serverctl.update_state(self.d)['version'], '0.8.11')

    def test_update_retry_keeps_hub(self):
        with self.installed(), mock.patch.object(serverctl, 'detach') as det, mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            (serverctl.BIN / 'switchboard-hub').rename(serverctl.BIN / 'switchboard-hub.old')
            serverctl.start_update(self.d, '0.8.11', SHA)
        self.assertNotIn('--no-hub', det.call_args.args[0])

    def test_a_server_with_no_release_key_says_what_to_do(self):
        with self.installed(), mock.patch.object(serverctl, 'detach') as det, \
                mock.patch.object(serverctl, 'update_keys', return_value=[]), \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            with self.assertRaisesRegex(PermissionError, 'install line'):
                serverctl.start_update(self.d, '0.8.11', SHA)
        det.assert_not_called()

    def test_the_release_keys_are_read_from_the_file_beside_the_server(self):
        with mock.patch.object(serverctl, 'HERE', self.d):
            self.assertEqual(serverctl.update_keys(), [])
            (self.d / 'update.pub').write_text(f'{KEY}\n\nnot a key\n{KEY[::-1]}\n')
            self.assertEqual(serverctl.update_keys(), [KEY])

    def test_bad_requests_are_refused(self):
        with self.installed(), mock.patch.object(serverctl, 'detach') as det, \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            for want, sha in (('0.8.11', 'nope'), ('../x', SHA), ('0.8.9', SHA)):
                with self.assertRaises(ValueError):
                    serverctl.start_update(self.d, want, sha)
            serverctl.start_update(self.d, '0.8.11', SHA)
            with self.assertRaises(RuntimeError, msg='one at a time'):
                serverctl.start_update(self.d, '0.8.11', SHA)
            self.assertEqual(det.call_count, 1)

    def test_two_taps_at_the_same_moment_start_one_updater(self):
        # Audit, server 12: the "already running" check and the start were two steps, so two requests could both pass.
        import threading
        started, go, out = [], threading.Barrier(6, timeout=10), []

        def slow(argv, name, log_to=None):
            started.append(argv)
            self.assertTrue(serverctl._starting.locked())

        def tap():
            go.wait()
            try:
                serverctl.start_update(self.d, '0.8.11', SHA)
                out.append('started')
            except RuntimeError as e:
                out.append(str(e))
        with self.installed(), mock.patch.object(serverctl, 'detach', side_effect=slow), \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            ts = [threading.Thread(target=tap) for _ in range(6)]
            for t in ts:
                t.start()
            for t in ts:
                t.join()
        self.assertEqual(len(started), 1)
        self.assertEqual(sorted(out), ['An update is already running.'] * 5 + ['started'])
        self.assertTrue((self.d / 'update' / 'lock').is_file())

    def test_a_lock_left_by_an_updater_that_died_does_not_block_the_next(self):
        with self.installed(), mock.patch.object(serverctl, 'detach') as det, \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            serverctl.start_update(self.d, '0.8.11', SHA)
            u = self.d / 'update'
            # the state file says it failed, the lock is still there, and it is not brand new
            (u / 'state.json').write_text(json.dumps({'step': 'downloading', 'ok': False, 'at': time.time()}))
            with self.assertRaises(RuntimeError, msg='a lock made a moment ago is left alone'):
                serverctl.start_update(self.d, '0.8.11', SHA)
            old = time.time() - serverctl.LOCK_FRESH - 5
            os.utime(u / 'lock', (old, old))
            serverctl.start_update(self.d, '0.8.11', SHA)
            self.assertEqual(det.call_count, 2)
            # one that went quiet for 15 minutes counts as failed, and its lock goes the same way
            (u / 'state.json').write_text(json.dumps({'step': 'downloading', 'ok': None, 'at': time.time() - serverctl.STALE_AFTER - 5}))
            os.utime(u / 'lock', (old, old))
            serverctl.start_update(self.d, '0.8.11', SHA)
            self.assertEqual(det.call_count, 3)

    def test_an_updater_that_could_not_start_leaves_nothing_running(self):
        with self.installed(), mock.patch.object(serverctl, 'detach', side_effect=OSError('no room')), \
                mock.patch.object(serverctl.releases_mod, 'repo', return_value='acme/board'):
            with self.assertRaises(OSError):
                serverctl.start_update(self.d, '0.8.11', SHA)
        self.assertFalse((self.d / 'update' / 'lock').exists())
        s = serverctl.update_state(self.d)
        self.assertEqual((s['ok'], s['error']), (False, "The update couldn't start (no room)."))

    def test_github_turned_off_means_no_updates(self):
        with self.installed(), mock.patch.object(serverctl.releases_mod, 'repo', return_value=None):
            with self.assertRaises(PermissionError):
                serverctl.start_update(self.d, '0.8.11', SHA)

    def test_an_update_that_went_quiet_counts_as_failed(self):
        u = self.d / 'update'
        u.mkdir()
        (u / 'state.json').write_text(json.dumps({'step': 'downloading', 'ok': None, 'at': 1000}))
        self.assertIsNone(serverctl.update_state(self.d, now=1000 + 60)['ok'])
        s = serverctl.update_state(self.d, now=1000 + serverctl.STALE_AFTER + 1)
        self.assertFalse(s['ok'])
        self.assertIn('Try again', s['error'])

    def test_logs_come_from_one_part(self):
        with self.assertRaises(ValueError):
            serverctl.logs('../../etc/passwd')
        logs = self.d / 'logs'
        logs.mkdir()
        (logs / 'hub.log').write_text(''.join(f'line {i}\n' for i in range(50)))
        with mock.patch.multiple(serverctl, SHARE=self.d, mode=mock.Mock(return_value='plain')):
            text = serverctl.logs('hub', 10)
        self.assertEqual(text.splitlines(), [f'line {i}' for i in range(40, 50)])

    def test_all_three_logs_follow_the_installation_after_rotation(self):
        parts = ('server', 'hub', 'downloads')
        for mode in ('launchd', 'plain', 'windows'):
            with self.subTest(mode=mode), mock.patch.dict(os.environ, SWITCHBOARD_BASE=str(self.d / 'base')), \
                    mock.patch.multiple(serverctl, HOME=self.d, SHARE=self.d, mode=mock.Mock(return_value=mode)):
                folder = serverctl.log_folder()
                folder.mkdir(parents=True, exist_ok=True)
                for part in parts:
                    (folder / (part + '.log.1')).write_text((part + ' old\n') * 5000)
                    (folder / (part + '.log')).write_text(part + '\n')
                for part in parts:
                    self.assertEqual(serverctl.logs(part, 10).splitlines(), [part + ' old'] * 9 + [part])
        with mock.patch.object(serverctl, 'mode', return_value='systemd'), \
                mock.patch.object(serverctl.subprocess, 'run') as run:
            for part, unit in zip(parts, ('switchboard', 'switchboard-hub', 'switchboard-downloads')):
                run.return_value.stdout = part
                self.assertEqual(serverctl.logs(part), part)
                self.assertEqual(run.call_args.args[0][3], unit)

    def test_a_hub_left_out_on_purpose_is_known_without_asking_it(self):
        with mock.patch.dict(serverctl.os.environ), mock.patch.object(serverctl, '_probe', side_effect=AssertionError('asked')):
            serverctl.os.environ.pop('SWITCHBOARD_HUB_URL', None)
            with self.installed(), mock.patch.object(serverctl.sys, 'platform', 'linux'):
                hub = self.d / 'bin' / 'switchboard-hub'
                self.assertTrue(serverctl.hub_installed())
                hub.rename(f'{hub}.old')
                self.assertTrue(serverctl.hub_installed(), 'an update is swapping it')
                Path(f'{hub}.old').unlink()
                self.assertFalse(serverctl.hub_installed(), '--no-hub')
                with mock.patch.dict(serverctl.os.environ, SWITCHBOARD_HUB_URL='http://192.0.2.1:8132'):
                    self.assertTrue(serverctl.hub_installed(), 'it runs somewhere else')
            with mock.patch.object(serverctl, 'BIN', self.d), mock.patch.object(serverctl, 'mode', return_value='checkout'), \
                    mock.patch.object(serverctl.sys, 'platform', 'linux'):
                self.assertTrue(serverctl.hub_installed(), 'a copy of the code')
            base = self.d / 'Switchboard'
            with mock.patch.object(serverctl.sys, 'platform', 'win32'), mock.patch.object(serverctl, 'HERE', base / 'app' / 'server'):
                base.mkdir()
                self.assertTrue(serverctl.hub_installed(), 'a copy of the code in a folder named app')
                (base / 'switchboard.ps1').write_text('')
                self.assertFalse(serverctl.hub_installed(), '-NoHub')
                (base / 'switchboard-hub.exe').write_text('')
                self.assertTrue(serverctl.hub_installed())

    def test_a_checkout_that_runs_under_systemd_shows_its_journal(self):
        # #247: mode() is "checkout" for any copy outside the install folder, and the log was then looked for in a file
        for pid, journal in ((os.getpid(), True), (1, False)):  # (1: the service is another server, not this one)
            calls = []

            def run(argv, **kw):
                calls.append(argv)
                return mock.Mock(stdout=f'MainPID={pid}\n' if argv[0] == 'systemctl' else 'from the journal\n', stderr='')
            with self.subTest(journal=journal), mock.patch.multiple(serverctl, SHARE=self.d, APP=self.d / 'app'), \
                    mock.patch.object(serverctl.sys, 'platform', 'linux'), \
                    mock.patch.object(serverctl.shutil, 'which', return_value='/bin/systemctl'), \
                    mock.patch.object(serverctl.subprocess, 'run', run):
                self.assertEqual(serverctl.mode(), 'checkout')
                text = serverctl.logs('hub', 20)
                if journal:
                    self.assertEqual(text, 'from the journal\n')
                    self.assertEqual(calls[-1][:4], ['journalctl', '--user', '-u', 'switchboard-hub'])
                else:
                    self.assertIn('There is no log at', text)

    def test_info_has_what_settings_shows(self):
        with self.installed(), mock.patch.object(serverctl, '_probe', return_value=None):
            i = serverctl.info(self.d)
        self.assertEqual((i['version'], i['mode'], i['can_manage']), ('0.8.10', 'systemd', True))
        self.assertFalse(i['hub']['running'])
        self.assertIn('get-server.sh | bash', i['install_line'])


# (serverctl.start_update refuses there too, with the same words: "On Windows, run the server installer again to update it.")
NOT_THERE = 'the updater refuses on Windows before it does anything (not_ours, which these tests switch off)'


class SelfUpdateTest(unittest.TestCase):
    URL = 'https://example.invalid/latest.json'

    def test_update_temp_is_private_and_cleaned_after_failure(self):
        with TemporaryDirectory() as folder:
            d = Path(folder)
            other = d / 'state.tmp'
            other.write_text('other')
            with mock.patch.object(os, 'fsync', side_effect=OSError()), self.assertRaises(OSError):
                selfupdate.State(d).put(step='start')
            self.assertEqual(other.read_text(), 'other')
            self.assertEqual(list(d.iterdir()), [other])

    def test_unexpected_health_reply(self):
        with mock.patch.object(serverctl, '_probe', return_value=b'[]'):
            self.assertFalse(serverctl.hub()['running'])

    def update(self, d, body, sha, manifest=None, sig=None, key=KEY, args=()):
        """One run with the release `manifest` and `sig` (made and signed here by default); returns (state, the installer)."""
        (d / 'state.json').write_text('{}')
        if manifest is None:
            manifest = json.dumps({'version': '0.8.11', 'files': {'server': {'sha256': hashlib.sha256(body).hexdigest()}}}).encode()
        if sig is None:
            sig = base64.b64encode(sign(SEED, manifest)) + b'\n'
        self.downloads = 0

        def fake_fetch(url, limit=0):
            if url == self.URL:
                return manifest
            self.assertEqual(url, self.URL + '.sig')
            if sig is False:
                raise urllib.error.HTTPError(url, 404, 'Not Found', None, None)
            return sig

        def fake_download(url, to, st):
            self.downloads += 1
            to.write_bytes(body)
            return hashlib.sha256(body).hexdigest()
        argv = ['selfupdate.py', '--version', '0.8.11', '--sha256', sha, '--repo', 'acme/board', '--dir', str(d),
                '--url', 'https://example.invalid/kit', '--list', self.URL, '--key', key, *args]
        with mock.patch.object(sys, 'argv', argv), mock.patch.object(selfupdate, 'download', fake_download), \
                mock.patch.object(selfupdate, 'fetch', fake_fetch), mock.patch.object(selfupdate, 'BIN', d), \
                mock.patch.object(selfupdate, 'SHARE', d), mock.patch.object(selfupdate, 'not_ours', return_value=None, create=True), \
                mock.patch.object(selfupdate, 'install', return_value=(0, [])) as inst:
            selfupdate.main()
        return json.loads((d / 'state.json').read_text()), inst

    @unittest.skipIf(os.name == 'nt', NOT_THERE)
    def test_a_release_that_is_not_signed_by_us_is_never_downloaded(self):
        body = kit_bytes()
        sha = hashlib.sha256(body).hexdigest()
        listed = lambda v='0.8.11', files=None: json.dumps(  # noqa: E731
            {'version': v, 'files': {'server': {'sha256': sha}} if files is None else files}).encode()
        other = base64.b64encode(keypair(b'x' * 32)[2]).decode()
        good = base64.b64encode(sign(SEED, listed()))
        cases = {
            'no signature': (dict(sig=False), "isn't signed"),
            'an empty one': (dict(sig=b'\n'), "isn't signed"),
            'not a signature': (dict(sig=b'<html>'), "doesn't match this server's release key"),
            'the list was changed after': (dict(manifest=listed() + b' ', sig=good), "doesn't match this server's release key"),
            'signed by someone else': (dict(key=other), "doesn't match this server's release key"),
            'an older signed list': (dict(manifest=listed('0.8.10')), 'is for 0.8.10, not 0.8.11'),
            'a list with no server': (dict(manifest=listed(files={})), 'no server in it'),
            'the app named another file': (dict(manifest=listed(files={'server': {'sha256': SHA}})), 'another file'),
        }
        for name, (kw, said) in cases.items():
            with self.subTest(name), TemporaryDirectory() as d:
                s, inst = self.update(Path(d), body, sha, **kw)
                inst.assert_not_called()
                self.assertEqual((self.downloads, s['ok']), (0, False))
                self.assertIn(said, s['error'])

    @unittest.skipIf(os.name == 'nt', NOT_THERE)
    def test_either_key_will_do_while_the_key_is_being_changed(self):
        body = kit_bytes()
        other = base64.b64encode(keypair(b'x' * 32)[2]).decode()
        with TemporaryDirectory() as d:
            s, _ = self.update(Path(d), body, hashlib.sha256(body).hexdigest(), key=other, args=('--key', KEY))
            self.assertTrue(s['ok'], s)

    @unittest.skipIf(os.name == 'nt', NOT_THERE)
    def test_old_signed_bridge_then_new_signature(self):
        body = kit_bytes()
        sha = hashlib.sha256(body).hexdigest()
        manifest = json.dumps({'version': '0.8.11', 'files': {'server': {'sha256': sha}}}).encode()
        new = base64.b64encode(keypair(b'x' * 32)[2]).decode()
        sig = base64.b64encode(sign(b'x' * 32, manifest))
        with TemporaryDirectory() as tmp:
            d = Path(tmp)
            self.assertFalse(self.update(d, body, sha, manifest, sig)[0]['ok'])
            self.assertTrue(self.update(d, body, sha, manifest)[0]['ok'])
            self.assertTrue(self.update(d, body, sha, manifest, sig, args=('--key', new))[0]['ok'])
            self.assertFalse(self.update(d, body, sha, manifest, key=new)[0]['ok'])

    def test_the_copy_finds_its_signature_check_with_nothing_on_the_path(self):
        # as the server runs it: python3 -I, from a copy in the state folder
        with TemporaryDirectory() as d:
            for f in ('selfupdate.py', 'ed25519.py'):
                shutil.copy(ROOT / 'server' / f, d)
            code = ("import runpy, sys; m = runpy.run_path(sys.argv[1]); "
                    "print(m['ed25519']().verify_b64(sys.argv[2], b'x', sys.argv[3]))")
            r = subprocess.run([sys.executable, '-I', '-c', code, str(Path(d) / 'selfupdate.py'), KEY,
                                base64.b64encode(sign(SEED, b'x')).decode()], capture_output=True, text=True, cwd=d)
            self.assertEqual(r.stdout.strip(), 'True', r.stderr)

    def test_a_kit_unpacks_to_its_one_folder(self):
        with TemporaryDirectory() as d:
            kit = Path(d) / 'kit.tar.gz'
            kit.write_bytes(kit_bytes())
            top = selfupdate.unpack(kit, Path(d) / 'out')
            self.assertEqual((top / 'VERSION').read_text().split()[0], '0.8.11')

    def test_a_kit_reaching_outside_is_refused(self):
        with TemporaryDirectory() as d:
            kit = Path(d) / 'kit.tar.gz'
            kit.write_bytes(kit_bytes(extra=[('../evil', b'x')]))
            with self.assertRaises(ValueError):
                selfupdate.unpack(kit, Path(d) / 'out')

    @unittest.skipIf(os.name == 'nt', NOT_THERE)
    def test_a_kit_that_does_not_match_is_never_installed(self):
        with TemporaryDirectory() as d:
            listed = json.dumps({'version': '0.8.11', 'files': {'server': {'sha256': SHA}}}).encode()
            s, inst = self.update(Path(d), kit_bytes(), SHA, manifest=listed)
            inst.assert_not_called()
            self.assertEqual((self.downloads, s['ok']), (1, False))
            self.assertIn('signed list', s['error'])

    @unittest.skipIf(os.name == 'nt', NOT_THERE)
    def test_a_matching_kit_is_installed_and_reported_done(self):
        with TemporaryDirectory() as d:
            d = Path(d)
            body = kit_bytes()
            s, inst = self.update(d, body, hashlib.sha256(body).hexdigest(), args=('--no-hub',))
            self.assertTrue(inst.call_args[0][1], '--no-hub is passed on')
            self.assertEqual((s['step'], s['ok']), ('done', True))
            self.assertFalse((d / 'work').exists())


# Stand-ins for systemd and launchd: a service's file in $FAKE_RUN says up or down, and FAKE_LOG has only what changed.
# With launchd it can also say "leaving N": stopped, but it still looks like one that runs for the next N looks. And
# "odd": launchctl words it in a way nobody knows.
SYSTEMCTL = """#!/bin/sh
shift
u="${2:-}"
case "$1" in
  show) [ ! -f "$FAKE_UNITS/$u.service" ] || echo "FragmentPath=$FAKE_UNITS/$u.service" ;;
  restart) echo "restart $u" >> "$FAKE_LOG"; echo up > "$FAKE_RUN/$u" ;;
  start) [ "$(cat "$FAKE_RUN/$u")" = up ] || { echo "start $u" >> "$FAKE_LOG"; echo up > "$FAKE_RUN/$u"; } ;;
esac
exit 0
"""
LAUNCHCTL = """#!/bin/sh
n=$(basename "${3:-$2}" .plist)
case "$1" in
  print) read -r is left < "$FAKE_RUN/$n"
         case "$is $left" in
           "up "*) ;;
           "odd "*) printf 'gui/501/%s = {\\n\\tcondition = fine\\n\\tjob state = running\\n}\\n' "$n"; exit 0 ;;
           "leaving 0") echo down > "$FAKE_RUN/$n"; exit 113 ;;
           "leaving "*) echo "leaving $((left - 1))" > "$FAKE_RUN/$n" ;;
           *) exit 113 ;;
         esac
         printf 'gui/501/%s = {\\n\\tpath = %s\\n\\tstate = running\\n}\\n' "$n" "$FAKE_UNITS/$n.plist" ;;
  bootout) [ "$(cat "$FAKE_RUN/$n")" = up ] || exit 3
           echo "stop $n" >> "$FAKE_LOG"; echo down > "$FAKE_RUN/$n" ;;
  bootstrap) echo "start $n" >> "$FAKE_LOG"; echo up > "$FAKE_RUN/$n" ;;
esac
exit 0
"""


class FailedUpdateTest(scripts.Scripts):
    """#476: what a failed update does to the services. The real updater and `switchboard` command, in a made-up home
    folder, with stand-ins for systemd, launchd, the release and the installer."""
    SYSTEMS = {'linux': ('Linux', '.config/systemd/user', '.service', ['switchboard', 'switchboard-hub', 'switchboard-downloads']),
               'darwin': ('Darwin', 'Library/LaunchAgents', '.plist',
                          ['com.switchboard.server', 'com.switchboard.hub', 'com.switchboard.downloads'])}
    homes = 0

    def lay_out(self, platform):
        """A new home folder with the three parts in it, all running. Returns the services' names."""
        uname, units, ext, names = self.SYSTEMS[platform]
        self.homes += 1
        self.home = self.tmp / f'home{self.homes}'
        self.share, self.bin = self.home / '.local' / 'share' / 'switchboard', self.home / '.local' / 'bin'
        self.units, self.up, self.log = self.home / units, self.home / 'up', self.home / 'calls.log'
        for d in (self.units, self.share / 'app' / 'server', self.bin, self.up, self.home / '.config' / 'switchboard'):
            d.mkdir(parents=True, exist_ok=True)
        self.shim('uname', scripts.UNAME % uname)
        self.shim('systemctl', SYSTEMCTL)
        self.shim('launchctl', LAUNCHCTL)
        shutil.copy(scripts.INSTALL / 'switchboard', self.bin / 'switchboard')
        for n in names:
            (self.units / f'{n}{ext}').write_text('')
            (self.up / n).write_text('up\n')
        self.log.write_text('')
        return names

    def update(self, platform, signed=True, installer=None, state=None, units=None):
        """One run of the updater; returns (its state, the installer's stand-in, what happened to the services)."""
        body = kit_bytes()
        sha = hashlib.sha256(body).hexdigest()
        listed = json.dumps({'version': '0.8.11', 'files': {'server': {'sha256': sha}}}).encode()
        sig = base64.b64encode(sign(SEED if signed else b'x' * 32, listed))
        d = (state or self.share) / 'update'
        d.mkdir(parents=True, exist_ok=True)
        (d / 'state.json').write_text('{}')

        def download(url, to, st):
            to.write_bytes(body)
            return sha
        env = dict(self.env, HOME=str(self.home), FAKE_LOG=str(self.log), FAKE_RUN=str(self.up),
                   FAKE_UNITS=str(units or self.units), SWITCHBOARD_SETTLE='5', SWITCHBOARD_RETRY_SLEEP='0',
                   **{f'SWITCHBOARD_{p}': str(scripts.free_port()) for p in ('PORT', 'HUB_PORT', 'DOWNLOADS_PORT')})
        argv = ['selfupdate.py', '--version', '0.8.11', '--sha256', sha, '--repo', 'acme/board', '--dir', str(d),
                '--url', 'https://example.invalid/kit', '--list', 'https://example.invalid/latest.json', '--key', KEY]
        with mock.patch.object(sys, 'argv', argv), mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(sys, 'platform', platform), \
                mock.patch.object(selfupdate, 'HOME', self.home), mock.patch.object(selfupdate, 'BIN', self.bin), \
                mock.patch.object(selfupdate, 'SHARE', self.share, create=True), \
                mock.patch.object(selfupdate, 'fetch', lambda url, limit=0: sig if url.endswith('.sig') else listed), \
                mock.patch.object(selfupdate, 'download', download), \
                mock.patch.object(selfupdate, 'install', side_effect=installer, return_value=(0, [])) as inst:
            selfupdate.main()
        return json.loads((d / 'state.json').read_text()), inst, self.log.read_text().splitlines()

    def test_a_refused_release_touches_no_service(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                names = self.lay_out(platform)
                (self.up / names[1]).write_text('down\n')  # it was down already: not the updater's to start
                s, inst, did = self.update(platform, signed=False)
                inst.assert_not_called()
                self.assertIn("doesn't match this server's release key", s['error'])
                self.assertEqual(did, [])

    def test_a_failed_installer_gets_only_the_stopped_parts_started(self):
        for platform in self.SYSTEMS:
            for crash in (False, True):
                with self.subTest(platform, crash=crash):
                    names = self.lay_out(platform)

                    def installer(*a):
                        (self.up / names[0]).write_text('down\n')
                        if crash:
                            raise OSError('no room')
                        return 1, ['it broke']
                    s, _, did = self.update(platform, installer=installer)
                    self.assertFalse(s['ok'])
                    self.assertEqual([x for x in did if not x.startswith('stop')], [f'start {names[0]}'])
                    self.assertEqual([(self.up / n).read_text() for n in names], ['up\n'] * 3)

    def test_a_failed_installer_that_stopped_nothing_leaves_all_as_it_is(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                self.lay_out(platform)
                s, _, did = self.update(platform, installer=lambda *a: (1, ['it broke']))
                self.assertEqual((s['ok'], did), (False, []))

    def swap(self):
        """What the installer does first: the new server goes in, and the one that runs stays as app.old."""
        old = self.share / 'app.old'
        if old.exists():
            shutil.rmtree(old)
        (self.share / 'app').rename(old)
        (self.share / 'app' / 'server').mkdir(parents=True)

    def test_an_installer_killed_after_the_swap_gets_every_part_restarted(self):
        for platform in self.SYSTEMS:
            for leftover in (False, True):  # with one, an earlier run was killed too
                with self.subTest(platform, leftover=leftover):
                    names = self.lay_out(platform)
                    if leftover:
                        (self.share / 'app.old').mkdir()

                    def installer(*a):
                        self.swap()
                        return -9, []
                    did = self.update(platform, installer=installer)[2]
                    verb = 'restart' if platform == 'linux' else 'start'
                    self.assertEqual([x for x in did if not x.startswith('stop')], [f'{verb} {n}' for n in names])

    def test_interrupted_download_swaps_restore_only_missing_downloads(self):
        self.lay_out('linux')
        downloads = self.share / 'downloads'
        for name in ('node', 'node.old', 'python.old'):
            (downloads / name).mkdir(parents=True)
            (downloads / name / 'build').write_text(name)
        with mock.patch.object(selfupdate, 'SHARE', self.share), mock.patch.object(selfupdate, 'BIN', self.bin), \
                mock.patch.object(selfupdate.subprocess, 'run'):
            selfupdate.repair(io.StringIO())
        self.assertEqual((downloads / 'node' / 'build').read_text(), 'node')
        self.assertEqual((downloads / 'python' / 'build').read_text(), 'python.old')

    def test_locked_rollback_keeps_both_installations_until_retry(self):
        self.lay_out('linux')
        app, python = self.share / 'app', self.share / 'python'
        (app / 'VERSION').write_text('1.0.0')
        self.swap()
        (app / 'VERSION').write_text('2.0.0')
        for name in ('python', 'python.old'):
            (self.share / name).mkdir()
            (self.share / name / 'build').write_text(name)
        rename = Path.rename
        def locked(path, dest):
            if path.name == 'python.old':
                raise PermissionError()
            return rename(path, dest)
        with mock.patch.object(selfupdate, 'SHARE', self.share), mock.patch.object(selfupdate, 'BIN', self.bin), \
                mock.patch.object(selfupdate.subprocess, 'run') as run:
            with mock.patch.object(Path, 'rename', locked):
                self.assertIs(selfupdate.repair(io.StringIO()), False)
            run.assert_not_called()
            self.assertEqual((python / 'build').read_text(), 'python')
            self.assertEqual((app / 'VERSION').read_text(), '2.0.0')
            self.assertTrue((self.share / 'app.old').exists())
            selfupdate.repair(io.StringIO())
            self.assertEqual((python / 'build').read_text(), 'python.old')
            self.assertEqual((app / 'VERSION').read_text(), '1.0.0')
            self.assertFalse((self.share / 'app.old').exists())
            self.assertTrue(run.called)

    def test_matching_version_does_not_discard_a_pending_hub_restore(self):
        self.lay_out('linux')
        self.swap()
        (self.share / 'app' / 'VERSION').write_text('2.0.0')
        (self.bin / 'switchboard-hub.old').write_text('previous')
        (self.bin / 'switchboard-hub').write_text('current')
        with mock.patch.multiple(selfupdate, HOME=self.home, SHARE=self.share, BIN=self.bin):
            selfupdate.clear_old('2.0.0')
        self.assertTrue((self.share / 'app.old').is_dir())
        self.assertEqual((self.bin / 'switchboard-hub.old').read_text(), 'previous')

    def test_pending_service_restore_is_left_for_the_installer(self):
        for backup in ('run/ports-was', '.config/systemd/user/switchboard-hub.service.old'):
            with self.subTest(backup):
                self.lay_out('linux')
                self.swap()
                if backup.startswith('run/'):
                    (self.share / backup).mkdir(parents=True, exist_ok=True)
                else:
                    (self.home / backup).touch()
                with mock.patch.multiple(selfupdate, HOME=self.home, SHARE=self.share, BIN=self.bin), \
                        mock.patch.object(selfupdate.sys, 'platform', 'linux'), \
                        mock.patch.object(selfupdate.subprocess, 'run') as run:
                    selfupdate.clear_old('1.0.0')
                    self.assertIs(selfupdate.repair(io.StringIO()), False)
                run.assert_not_called()
                self.assertTrue((self.share / 'app.old').is_dir())

    def test_unreadable_new_version_preserves_previous_server_for_installer(self):
        self.lay_out('linux')
        (self.share / 'app' / 'VERSION').write_text('1.0.0')
        self.swap()
        with mock.patch.object(selfupdate, 'SHARE', self.share), mock.patch.object(selfupdate, 'BIN', self.bin):
            selfupdate.clear_old('1.0.0')
        self.assertEqual((self.share / 'app.old' / 'VERSION').read_text(), '1.0.0')

    def test_an_old_app_folder_left_by_an_earlier_update_restarts_nothing(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                self.lay_out(platform)
                (self.share / 'app.old').mkdir()
                self.assertEqual(self.update(platform, installer=lambda *a: (1, ['it broke']))[2], [])

    def test_an_update_removes_only_its_own_kit_and_lock(self):
        self.lay_out('linux')
        d = self.share / 'update'
        d.mkdir()
        (d / 'lock').write_text('1')

        def installer(top, no_hub, st, *a):  # another update took over meanwhile
            (d / 'lock').unlink()
            (d / 'lock').write_text('2')
            (d / 'work').mkdir(exist_ok=True)
            (d / 'work' / 'kit.tar.gz').write_text('the other one')
            (d / 'state.json').write_text('{"step": "the other one"}')
            st.put(step='restarting')
            return 1, ['it broke']
        s = self.update('linux', installer=installer)[0]
        self.assertEqual(s, {'step': 'the other one'})
        self.assertEqual((d / 'lock').read_text(), '2')
        self.assertEqual((d / 'work' / 'kit.tar.gz').read_text(), 'the other one')
        self.assertEqual(sorted(p.name for p in d.iterdir() if p.name.startswith('work')), ['work'])

    @unittest.skipIf(os.name == 'nt', 'the updater does nothing on Windows')
    def test_while_another_update_runs_nothing_is_touched(self):
        import fcntl
        self.lay_out('linux')
        kit = self.share / 'update' / 'work-999999999'  # the running installer's: its updater may be gone
        kit.mkdir(parents=True)
        (self.share / 'app.old').mkdir()
        with open(self.share / 'install.lock', 'a') as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            s, inst, did = self.update('linux')
        inst.assert_not_called()
        self.assertEqual((s['ok'], did), (False, []))
        self.assertEqual(s['error'], 'An update is already running on this computer. If it never ends, restart the home computer.')
        self.assertTrue(kit.is_dir() and (self.share / 'app.old').is_dir())
        self.assertTrue(self.update('linux')[0]['ok'])  # the lock file stays, and blocks nothing

    @unittest.skipIf(os.name == 'nt', 'the updater does nothing on Windows')
    def test_a_lock_that_cannot_be_made_ends_it_and_a_disk_without_locks_does_not(self):
        import errno, fcntl
        self.lay_out('linux')
        with mock.patch.object(fcntl, 'flock', side_effect=OSError(errno.ENOLCK, 'No locks available')):
            self.assertTrue(self.update('linux')[0]['ok'])
        (self.share / 'install.lock').unlink()
        (self.share / 'install.lock').mkdir()
        s, inst, did = self.update('linux')
        inst.assert_not_called()
        self.assertEqual((s['ok'], did), (False, []))
        self.assertIn('could not write in ~/.local/share/switchboard', s['error'])

    def test_an_old_server_that_still_runs_is_left_for_the_installer(self):
        for running, stays in (('1.0.0', True), ('2.0.0', False), (None, False)):  # the folder has 2.0.0
            with self.subTest(running):
                self.lay_out('linux')
                (self.share / 'app.old').mkdir()
                (self.share / 'app' / 'VERSION').write_text('2.0.0 (abc1234)\n')
                with mock.patch.object(selfupdate, 'SHARE', self.share), mock.patch.object(selfupdate, 'BIN', self.bin):
                    selfupdate.clear_old(running)
                self.assertEqual((self.share / 'app.old').is_dir(), stays)

    def test_an_update_that_lost_its_place_during_the_download_installs_nothing(self):
        self.lay_out('linux')
        d = self.share / 'update'
        d.mkdir()
        (d / 'lock').write_text('1')
        unpack = selfupdate.unpack

        def slow(kit, into):
            (d / 'lock').unlink()
            (d / 'lock').write_text('2')
            return unpack(kit, into)
        with mock.patch.object(selfupdate, 'unpack', slow):
            _, inst, did = self.update('linux')
        inst.assert_not_called()
        self.assertEqual(did, [])

    def test_an_installer_that_put_the_old_server_back_restarts_nothing(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                self.lay_out(platform)

                def installer(*a):
                    self.swap()
                    shutil.rmtree(self.share / 'app')
                    (self.share / 'app.old').rename(self.share / 'app')
                    return 1, ['it broke']
                self.assertEqual(self.update(platform, installer=installer)[2], [])

    def test_on_a_mac_a_part_that_stops_slowly_is_started_once_it_is_gone(self):
        names = self.lay_out('darwin')

        def installer(*a):
            (self.up / names[0]).write_text('leaving 3\n')
            (self.up / names[2]).write_text('down\n')
            return 1, ['it broke']
        did = self.update('darwin', installer=installer)[2]
        self.assertEqual([x for x in did if not x.startswith('stop')], [f'start {names[2]}', f'start {names[0]}'])
        self.assertEqual([(self.up / n).read_text() for n in names], ['up\n'] * 3)

    def test_on_a_mac_a_part_launchctl_says_nothing_clear_about_is_started(self):
        names = self.lay_out('darwin')

        def installer(*a):
            (self.up / names[1]).write_text('odd\n')
            return 1, ['it broke']
        self.assertEqual(self.update('darwin', installer=installer)[2], [f'start {names[1]}'])

    def test_the_state_folder_may_be_set_in_a_drop_in_or_from_the_home_folder(self):
        drop = '.config/systemd/user/switchboard.service.d/own.conf'
        for where, text in ((drop, '[Service]\nEnvironment=A=b "SWITCHBOARD_STATE_DIR=%h/my data"\n'),
                            ('.local/share/switchboard/env', 'export SWITCHBOARD_STATE_DIR="$HOME/my data"\n'),
                            ('.local/share/switchboard/env', 'export SWITCHBOARD_STATE_DIR="${HOME}/my data"\n')):
            with self.subTest(text):
                self.lay_out('linux')
                f = self.home / where
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(text)
                self.assertTrue(self.update('linux', state=self.home / 'my data')[0]['ok'])

    def test_an_updater_with_another_state_folder_does_nothing(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                self.lay_out(platform)
                other = self.home / 'other'
                s, inst, did = self.update(platform, state=other)
                inst.assert_not_called()
                self.assertEqual((s['ok'], did), (False, []))
                self.assertIn("isn't the one of the server installed here", s['error'])
                self.assertIn('SWITCHBOARD_STATE_DIR in ~/.config/switchboard/server.env', s['error'])  # what to do
                # unless the server installed here is set to use that folder
                (self.home / '.config' / 'switchboard' / 'server.env').write_text(f'SWITCHBOARD_STATE_DIR="{other}"\n')
                self.assertTrue(self.update(platform, state=other)[0]['ok'])

    def test_an_updater_in_another_home_does_nothing(self):
        for platform in self.SYSTEMS:
            with self.subTest(platform):
                self.lay_out(platform)
                real = self.home / 'real'  # the services that run belong to this home, not to the updater's
                shutil.copytree(self.units, real)
                s, inst, did = self.update(platform, units=real)
                inst.assert_not_called()
                self.assertEqual((s['ok'], did), (False, []))
                self.assertIn('belong to another home folder', s['error'])

    def test_on_windows_the_updater_does_nothing(self):
        self.lay_out('linux')
        s, inst, did = self.update('win32')
        inst.assert_not_called()
        self.assertEqual((s['ok'], did), (False, []))
        self.assertIn('On Windows', s['error'])


# The helper as `switchboard uninstall` asks it to take itself out of Claude Code.
HELPER = '''import os, sys
open(os.environ['FAKE_LOG'], 'a').write('helper ' + ' '.join(sys.argv[1:]) + '\\n')
sys.exit(int(os.environ.get('FAKE_HELPER_RC') or 0))
'''
NODE = '''#!/bin/sh
echo "node $*" >> "$FAKE_LOG"
[ -z "${FAKE_NODE_FAILS:-}" ] || { echo "its service would not stop" >&2; exit 1; }
rm -f "$HOME/.config/switchboard/node.json"
echo "Removed the link to the hub."
'''
SERVICES = '''#!/bin/sh
echo "services $*" >> "$FAKE_LOG"
exit 0
'''


class UninstallTest(scripts.Scripts):
    """`switchboard uninstall [--purge]`: one command for the helper, the node, the server and Switchboard's own
    Python, in that order. Settings, history and keys stay unless --purge is given."""

    def setUp(self):
        super().setUp()
        self.shim('uname', scripts.UNAME % 'Darwin')
        self.shim('launchctl', SERVICES)
        self.cfg = self.home / '.config' / 'switchboard'
        self.helper = self.home / '.claude' / 'switchboard'
        self.agents = self.home / 'Library' / 'LaunchAgents'
        self.logs = self.home / 'Library' / 'Logs' / 'Switchboard'
        for d in (self.cfg, self.helper / 'queue', self.agents, self.logs, self.bin, self.share / 'app' / 'server',
                  self.share / 'downloads' / 'node', self.home / 'Library' / 'Caches', self.share / 'python' / 'bin', self.share / 'logs', self.share / 'update'):
            d.mkdir(parents=True)
        for f in (self.cfg / 'server.json', self.cfg / 'fleet.json', self.cfg / 'node.json', self.cfg / 'term.key',
                  self.share / 'history.jsonl', self.share / 'env', self.logs / 'server.log',
                  self.agents / 'com.switchboard.server.plist', self.agents / 'com.switchboard.hub.plist',
                  self.agents / 'com.other.thing.plist', self.bin / 'switchboard-hub', self.bin / 'other-program'):
            f.write_text('x')
        shutil.copy(ROOT / 'server' / 'leftovers.py', self.share / 'app' / 'server')
        (self.helper / 'sb.py').write_text(HELPER)
        (self.home / '.claude' / 'settings.json').write_text('{"model": "opus"}')
        node = self.bin / 'switchboard-node'
        node.write_text(NODE)
        node.chmod(0o755)
        self.ctl = self.bin / 'switchboard'
        shutil.copy(scripts.INSTALL / 'switchboard', self.ctl)
        self.ctl.chmod(0o755)

    def uninstall(self, *args, **env):
        return self.run_script(self.ctl, 'uninstall', *args, **env)

    def calls(self):
        log = Path(self.env['FAKE_LOG'])
        return log.read_text().splitlines() if log.exists() else []

    def gone(self, *paths):
        return [str(p.relative_to(self.home)) for p in paths if p.exists()]

    def program_paths(self):
        return (self.share / 'app', self.share / 'downloads', self.share / 'python', self.share / 'update', self.share / 'env',
                self.bin / 'switchboard', self.bin / 'switchboard-hub', self.bin / 'switchboard-node', self.helper / 'sb.py',
                self.agents / 'com.switchboard.server.plist', self.agents / 'com.switchboard.hub.plist', self.cfg / 'node.json')

    def test_everything_goes_in_order_and_your_data_stays(self):
        code, out = self.uninstall('--yes')
        self.assertEqual(code, 0, out)
        calls = self.calls()
        self.assertEqual((calls[0], calls[-1]), ('helper uninstall', 'node uninstall'), 'the helper first, the node last')
        uid = os.getuid()
        self.assertEqual([c for c in calls if 'bootout' in c],
                         [f'services bootout gui/{uid}/com.switchboard.{p}' for p in ('server', 'downloads', 'hub')])
        self.assertEqual(self.gone(*self.program_paths()), [])
        # what is the user's own stays, and so does everything that is not Switchboard's
        for p in (self.cfg / 'server.json', self.cfg / 'fleet.json', self.cfg / 'term.key', self.share / 'history.jsonl',
                  self.logs / 'server.log', self.helper / 'queue', self.agents / 'com.other.thing.plist',
                  self.bin / 'other-program', self.home / '.claude' / 'settings.json'):
            self.assertTrue(p.exists(), p)
        self.assertEqual(out, '''Switchboard is removed from this computer.
Removed:
  the helper: its hooks, status line and tools are out of Claude Code (~/.claude)
  the server, its hub, its downloads and what started them
  Switchboard's own Python
  the switchboard command
Left on this computer:
  ~/.config/switchboard  settings and keys
  ~/.local/share/switchboard  history and logs
  ~/Library/Logs/Switchboard  logs
  ~/.claude/switchboard  the helper's own files
Settings, history and keys are kept in case you install it again. Delete those folders if you do not want them.
Your other computers each have their own copy. Run this on them too.
Last, switchboard-node, which links this computer to a server. A terminal inside Switchboard closes here.
  Removed the link to the hub.
''')

    def test_purge_takes_settings_history_and_keys_too(self):
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.gone(self.cfg, self.share, self.logs, self.helper, *self.program_paths()), [])
        for p in (self.home / '.claude' / 'settings.json', self.bin / 'other-program', self.agents / 'com.other.thing.plist'):
            self.assertTrue(p.exists(), p)
        for line in ('  ~/.config/switchboard  settings and keys', '  ~/.local/share/switchboard  history and logs',
                     "  ~/.claude/switchboard  the helper's own files", 'Nothing of Switchboard is left on this computer.'):
            self.assertIn(line + '\n', out)
        self.assertNotIn('Left on this computer', out)

    def test_a_part_that_will_not_go_is_said_and_the_rest_still_goes(self):
        code, out = self.uninstall('--purge', '--yes', FAKE_NODE_FAILS='1', FAKE_HELPER_RC='1')
        self.assertEqual(code, 0, out)
        self.assertTrue((self.bin / 'switchboard-node').exists() and (self.helper / 'sb.py').exists())
        self.assertIn('  ~/.claude/switchboard/sb.py  the helper, which could not take itself out of Claude Code. Its hooks', out)
        self.assertIn('  its service would not stop\n'
                      '  ~/.local/bin/switchboard-node could not remove itself. Run: switchboard-node uninstall\n', out)
        self.assertNotIn('Nothing of Switchboard is left', out)
        # a helper that is still in Claude Code keeps the Python it runs with, even with --purge
        self.assertTrue((self.share / 'python' / 'bin').is_dir())
        self.assertIn("  ~/.local/share/switchboard/python  Switchboard's own Python, which the helper still uses\n", out)
        self.assertEqual(self.gone(self.share / 'app', self.bin / 'switchboard-hub', self.bin / 'switchboard', self.cfg / 'server.json'), [])
        self.assertTrue((self.cfg / 'node.json').exists(), 'a node that is still here keeps its link')

    def test_only_a_server_here_and_nothing_else(self):
        for p in (self.helper, self.share / 'python'):
            shutil.rmtree(p)
        (self.bin / 'switchboard-node').unlink()
        code, out = self.uninstall('--yes')
        self.assertEqual(code, 0, out)
        self.assertEqual(self.calls()[0].split()[0], 'services', 'no helper and no node to ask')
        self.assertNotIn('helper', out)
        self.assertNotIn('switchboard-node', out)
        self.assertNotIn('Python', out)

    def test_an_option_it_does_not_know_removes_nothing(self):
        code, out = self.uninstall('--everything')
        self.assertEqual(code, 2, out)
        self.assertIn('usage: switchboard uninstall [--purge] [--yes]', out)
        self.assertEqual(self.calls(), [])
        self.assertTrue(self.ctl.exists() and (self.share / 'app').exists())


class ManifestTest(unittest.TestCase):
    def test_the_list_names_the_kit_of_this_version_only(self):
        with TemporaryDirectory() as d:
            d = Path(d)
            (d / 'Switchboard-mac.zip').write_bytes(b'mac')
            (d / 'Switchboard-mac.zip.build').write_text('20261023120000')
            kit = d / 'switchboard-server-kit.tar.gz'
            kit.write_bytes(kit_bytes('0.8.11'))
            m = json.loads(publish_render.make_manifest(str(d), '0.8.11', str(kit)))
            self.assertEqual(m['files']['server']['sha256'], hashlib.sha256(kit.read_bytes()).hexdigest())
            m = json.loads(publish_render.make_manifest(str(d), '0.8.12', str(kit)))
            self.assertNotIn('server', m['files'])


if __name__ == '__main__':
    unittest.main()
