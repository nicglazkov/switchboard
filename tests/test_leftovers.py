"""What an uninstall finds outside the programs (server/leftovers.py), and that the whole of it finishes: `switchboard
uninstall --purge` after a real install and a real helper, compared with every file that is then still in the home
folder; the same from a terminal inside Switchboard, where stopping the hub or the node ends the uninstall; and
switchboard.ps1 with a second server beside the real one (only where PowerShell is). All in throwaway home folders."""
import ast, io, json, os, re, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'server'))
import leftovers  # noqa: E402
from tests import test_install_server as scripts  # noqa: E402

BUDGET = json.dumps({'daily': 14.3, 'five_hour': None, 'lifted_until': None,
                     'hard': {'on': False, 'daily': 20.0, 'five_hour': None}})

NODE = '''#!/bin/sh
echo "node $*" >> "$FAKE_LOG"
cd "$HOME"
rm -f .config/switchboard/node.json .local/bin/switchboard-node
[ "$2" = --purge ] && rm -f .config/switchboard/device.key .config/switchboard/keys.lock .local/share/switchboard/paired.json
rmdir .config/switchboard .local/share/switchboard 2>/dev/null
echo "Removed the program."
[ -z "$FAKE_ENDS_WITH_NODE" ] || kill -9 $PPID
exit 0
'''
SYSTEMCTL = '''#!/bin/sh
echo "$*" >> "$FAKE_LOG"
if [ -n "$FAKE_ENDS_WITH_HUB" ]; then case "$*" in *"stop switchboard-hub") kill -9 $PPID ;; esac; fi
exit 0
'''
SECURITY = '''#!/bin/sh
echo "security $*" >> "$FAKE_LOG"
n=$(cat "$FAKE_LOG.keys" 2>/dev/null || echo 0)
[ "$n" -gt 0 ] || exit 44
[ "$1" = delete-generic-password ] && echo $((n - 1)) > "$FAKE_LOG.keys"
exit 0
'''
PUB = 'ssh-ed25519 AAAAC3Nz switchboard@studio\n'
LINE = 'command="/usr/bin/python3 /opt/me/.claude/switchboard/sb.py rpc",no-port-forwarding ' + PUB
MINE = 'ssh-ed25519 AAAAmine me@laptop\n'


class Home(scripts.Installs):
    def setUp(self):
        super().setUp()
        self.shim('systemctl', SYSTEMCTL)
        self.shim('launchctl', scripts.LOGGED)
        self.shim('security', SECURITY)
        self.shim('loginctl', '#!/bin/sh\necho no\n')
        self.cfg = self.home / '.config' / 'switchboard'
        self.claude = self.home / '.claude'
        self.log = Path(self.env['FAKE_LOG'])

    def put(self, *paths, text='x'):
        for p in paths:
            f = self.home / p
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(text)

    def laid_out(self, system='Linux'):
        """The programs by hand, as an install leaves them."""
        self.shim('uname', scripts.UNAME % system)
        self.put('.local/share/switchboard/app/server/server.py', '.local/share/switchboard/history.jsonl', '.local/bin/switchboard-hub',
                 '.config/switchboard/server.json', '.config/switchboard/node.json', '.config/switchboard/device.key',
                 '.config/systemd/user/switchboard.service', '.config/systemd/user/switchboard-hub.service')
        self.list_in(self.share / 'app' / 'server')
        shutil.copy(scripts.INSTALL / 'switchboard', self.bin / 'switchboard')
        self.node()

    def list_in(self, d):
        shutil.copy(ROOT / 'server' / 'leftovers.py', d)

    def node(self):
        self.put('.local/bin/switchboard-node', text=NODE)
        (self.bin / 'switchboard-node').chmod(0o755)

    def files(self):
        return sorted(str(p.relative_to(self.home)) for p in self.home.rglob('*')
                      if (not p.is_dir() or p.is_symlink()) and 'com.apple.python' not in p.parts)  # Apple's Python keeps its cache there

    def uninstall(self, *args, **env):
        return self.run_script(self.bin / 'switchboard', 'uninstall', *args, **env)

# What the app leaves, the app itself (which stays), and how the list names it: of the computer the test runs on.
if sys.platform == 'darwin':
    APP_FILES = ['Library/Logs/Switchboard/server.log', 'Library/Logs/switchboard-node.log', 'Library/Logs/switchboard-node.log.1'] + [
        f'Library/{p}' % leftovers.APP_ID for p in ('Application Support/%s/settings.json', 'Preferences/%s.plist', 'Caches/%s/a',
                                                    'HTTPStorages/%s/a', 'Saved Application State/%s.savedState/a')]
    APP, APP_NAMED = 'Applications/Switchboard.app/Contents/Info.plist', '~/Applications/Switchboard.app  the app.'
else:
    APP_FILES = ['.config/Switchboard/settings.json', '.local/state/switchboard/logs/Switchboard.log']
    APP, APP_NAMED = '.local/bin/switchboard-app', '~/.local/bin/switchboard-app  the app.'


class WholeTest(Home):
    def test_uninstall_cleans_only_switchboard_apple_python_cache(self):
        self.laid_out(system='Darwin')
        base = self.home / 'Library' / 'Caches' / 'com.apple.python'
        h = str(self.home).lstrip('/')
        sb_srv = base / h / '.local/share/switchboard/app/server/server.pyc'
        sb_hlp = base / h / '.claude/switchboard/sb.pyc'
        other = base / 'Users/someone/other-tool/app.pyc'
        for p in (sb_srv, sb_hlp, other):
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b'pyc')
        code, out = self.uninstall('--yes')
        self.assertEqual(code, 0, out)
        self.assertFalse(sb_srv.exists(), 'server pycache under com.apple.python removed')
        self.assertFalse(sb_hlp.exists(), 'helper pycache under com.apple.python removed')
        self.assertTrue(other.exists(), 'unrelated user pycache untouched')

    def test_purge_leaves_only_what_is_the_persons_own_and_names_it(self):
        self.put('.claude/settings.json', text='{"model": "opus"}')
        self.put('.claude/CLAUDE.md', text='# Mine\n')
        self.put('.claude.json', text='{"projects": {}}')
        kit = self.kit('1.0.0')
        self.list_in(kit.parents[2] / 'server')
        code, out = self.run_script(kit, '--yes', '--no-setup', '--plain', '--no-service', '--hub-binary', self.hub('A'),
                                    SWITCHBOARD_INSTALL_WAIT='20')
        self.assertEqual(code, 0, out)
        helper = self.claude / 'switchboard'
        helper.mkdir(exist_ok=True)
        shutil.copy(ROOT / 'agent' / 'sb.py', helper)
        acct = self.home / '.claude-work'
        self.put('.claude-work/settings.json', '.claude-work/.claude.json', text='{}')
        self.put('.claude/switchboard/accounts.json', text=json.dumps({'accounts': [{'id': 'work', 'home': str(acct)}]}))
        code, out = self.run_script(self.shim('sbinstall', f'exec "{sys.executable}" "{helper}/sb.py" install\n'))
        self.assertEqual(code, 0, out)
        self.assertIn('sb.py', (self.claude / 'settings.json').read_text())
        self.node()
        for n in ('server', 'setup', 'fleet', 'apns', 'downloads', 'reaper', 'caps', 'stars', 'groups', 'node', 'node-port'):
            self.put(f'.config/switchboard/{n}.json')
        self.put('.config/switchboard/budget.json', '.config/switchboard/budget.work.json', text=BUDGET)
        self.put('.config/switchboard/term.key', '.config/switchboard/device.key', '.config/switchboard/server.json.bak',
                 '.config/switchboard/server.json.bad-20261201-101010', '.config/switchboard/node-port.json.812.3.tmp', '.config/switchboard/build-hosts.env',
                 '.local/share/switchboard/paired.json', '.local/share/switchboard/history.jsonl', '.cache/switchboard/a',
                 *APP_FILES, APP,
                 '.claude/settings.json.bak-sb-notadate', '.claude.json.bak-sb-computer-use', '.claude/switchboard/secrets.json')
        self.put('.claude/CLAUDE.md.bak-sb-20261201-101010', text='# Mine\nan old rule of mine\n')
        self.put('.claude/CLAUDE.md.bak-sb-20261202-101010', text='# Mine\n')
        self.put('.ssh/switchboard_ed25519', '.ssh/id_other', '.ssh/known_hosts')
        self.put('.ssh/switchboard_ed25519.pub', text=PUB)
        self.put('.ssh/authorized_keys', text=MINE + LINE)
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual(code, 0, out)
        stays = [APP, '.claude-work/.claude.json', '.claude-work/settings.json', '.claude.json', '.claude/CLAUDE.md',
                 '.claude/CLAUDE.md.bak-sb-20261201-101010', '.claude/settings.json', '.claude/settings.json.bak-sb-notadate',
                 '.config/switchboard/build-hosts.env', '.ssh/authorized_keys', '.ssh/id_other', '.ssh/known_hosts']
        # Apple's own Python keeps its standard library there, compiled, for whatever ran it. That isn't ours
        apples = ('Library/Caches/com.apple.python/Applications/', 'Library/Caches/com.apple.python/Library/',
                  'Library/Caches/com.apple.python/private/')  # (the last: this test's own guard, from its temporary folder)
        self.assertEqual([f for f in self.files() if not f.startswith(apples)], sorted(stays), out)
        self.assertEqual((self.home / '.ssh' / 'authorized_keys').read_text(), MINE)
        self.assertEqual(json.loads((self.claude / 'settings.json').read_text())['model'], 'opus')
        for line in ('~/.claude-work  an account you added', 'CLAUDE.md.bak-sb-20261201-101010  a copy from before',
                     '~/.config/switchboard  files Switchboard did not make: build-hosts.env', APP_NAMED,
                     '~/.ssh/known_hosts  the host keys'):
            self.assertIn(line, out.split('Left on this computer:')[1])
        self.assertNotIn('Nothing of Switchboard is left', out)

    def test_an_account_that_could_not_be_cleaned_keeps_the_helper_its_hooks_run(self):
        self.laid_out()
        helper = self.claude / 'switchboard'
        helper.mkdir(parents=True)
        shutil.copy(ROOT / 'agent' / 'sb.py', helper)
        rows = [{'id': n, 'home': str(self.home / f'.claude-{n}')} for n in ('work', 'other')]
        self.put('.claude/switchboard/accounts.json', text=json.dumps({'accounts': rows}))
        self.put('.claude/settings.json', '.claude-work/settings.json', '.claude-other/settings.json', text='{}')
        code, out = self.run_script(self.shim('sbinstall', f'exec "{sys.executable}" "{helper}/sb.py" install\n'))
        self.assertEqual(code, 0, out)
        hooks = (self.home / '.claude-work/settings.json').read_text()
        self.assertIn('sb.py', hooks)
        self.put('.claude-work/settings.json', text=hooks + '}')
        code, out = self.uninstall('--purge', '--yes')
        self.assertTrue((helper / 'sb.py').exists(), out)
        self.assertTrue((helper / 'accounts.json').exists(), out)
        left = out.split('Left on this computer:')[1]
        self.assertRegex(left, r'\.claude-work/settings\.json.*To try again, run: ".*" ".*/sb\.py" uninstall')
        self.assertNotIn('sb.py', (self.home / '.claude-other/settings.json').read_text())
        self.assertNotIn('Nothing of Switchboard is left', out)
        self.put('.claude-work/settings.json', text=hooks)  # and that command finishes it
        code, out = self.run_script(self.shim('sbuninstall', f'exec "{sys.executable}" "{helper}/sb.py" uninstall\n'))
        self.assertEqual((code, out), (0, ''))
        self.assertNotIn('sb.py', (self.home / '.claude-work/settings.json').read_text())

    def test_purge_keeps_the_home_computers_backups_and_says_where_they_are(self):
        self.laid_out()
        self.put('.local/share/switchboard/home-backup/a.sbk', text='sealed')
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual((code, self.files()), (0, ['.local/share/switchboard/home-backup/a.sbk']), out)
        self.assertIn('~/.local/share/switchboard/home-backup  backups of the home computer', out.split('Left on this computer:')[1])
        self.assertNotIn('Nothing of Switchboard is left', out)
        self.assertNotIn('Still here', out)

    def test_what_the_installer_remembers_goes_and_is_not_called_history(self):
        script = scripts.INSTALL / 'install-server.sh'
        for go in (lambda: self.uninstall('--yes'), lambda: self.run_script(script, '--uninstall', '--plain')):
            self.laid_out()
            (self.share / 'history.jsonl').unlink()
            self.put(*(f'.local/share/switchboard/{n}' for n in ('no-service', 'install.lock', 'env', 'env.new', 'app.new/a', 'app.gone/a', 'app.bad/a', 'app.bad-12/a',
                                                                 'python.bad-12/a', 'python.new/a', 'downloads.new/a', 'downloads.old/a')),
                     *(f'.local/bin/{n}' for n in ('switchboard.new', 'switchboard-hub.new', 'switchboard-hub.old.new')),
                     *(f'.config/systemd/user/{n}' for n in ('switchboard-hub.service.old', 'switchboard.service.new')))
            code, out = go()
            self.assertEqual(code, 0, out)
            self.assertEqual([f for f in self.files() if f.startswith(('.local/share', '.local/bin/switchboard-hub', '.local/bin/switchboard.', '.config/systemd'))], [], out)
            self.assertNotIn('history and logs', out)

    def test_normal_uninstall_preserves_unrelated_names_starting_like_an_update(self):
        script = scripts.INSTALL / 'install-server.sh'
        for go in (lambda: self.uninstall('--yes'), lambda: self.run_script(script, '--uninstall', '--plain')):
            self.laid_out()
            others = ('app.badges', 'python.bad-12-notes')
            self.put(*(f".local/share/switchboard/{f}" for f in others), text='mine')
            code, out = go()
            self.assertEqual(code, 0, out)
            for f in others:
                self.assertEqual((self.share / f).read_text(), 'mine')

    def test_a_program_the_installer_moved_aside_is_named_and_stays(self):
        for args in (('--yes',), ('--purge', '--yes')):
            with self.subTest(args):
                self.laid_out()
                self.put('.local/bin/switchboard-before', text='mine')
                code, out = self.uninstall(*args)
                self.assertEqual(code, 0, out)
                self.assertEqual((self.bin / 'switchboard-before').read_text(), 'mine')
                self.assertIn('~/.local/bin/switchboard-before  a program that was called switchboard before the server came',
                              out.split('Left on this computer:')[-1])
                self.assertNotIn('Nothing of Switchboard is left', out)

    def test_an_empty_backups_folder_goes(self):
        self.laid_out()
        (self.share / 'home-backup').mkdir(parents=True)
        code, out = self.uninstall('--purge', '--yes')
        self.assertFalse(self.share.exists(), out)

    def test_nothing_is_left_is_said_when_that_is_so(self):
        self.laid_out()
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual((code, self.files()), (0, []), out)
        self.assertIn('Nothing of Switchboard is left on this computer.\n', out)
        self.assertNotIn('Left on this computer', out)

    def test_it_is_not_said_when_the_places_could_not_be_checked(self):
        self.laid_out()
        (self.share / 'app' / 'server' / 'leftovers.py').write_text('import sys; print("removed\\tone thing"); sys.exit(1)\n')
        code, out = self.uninstall('--purge', '--yes')
        self.assertIn('Not every place could be checked', out)
        self.assertNotIn('Nothing of Switchboard is left', out)

    def test_keys_stay_and_are_named_when_nobody_could_be_asked(self):
        self.laid_out('Darwin')
        Path(str(self.log) + '.keys').write_text('3')
        self.put('.ssh/switchboard_ed25519')
        self.put('.ssh/switchboard_ed25519.pub', text=PUB)
        code, out = self.uninstall('--purge')
        self.assertEqual(code, 0, out)
        left = out.split('Left on this computer:')[1]
        self.assertIn('keys in the Mac keychain', left)
        self.assertIn('~/.ssh/switchboard_ed25519  the ssh key', left)
        self.assertNotIn('delete-generic-password', self.log.read_text())
        self.laid_out('Darwin')
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual(Path(str(self.log) + '.keys').read_text().strip(), '0')
        self.assertFalse((self.home / '.ssh' / 'switchboard_ed25519').exists())
        self.assertNotRegex(self.log.read_text(), r'security .*-[wg]\b')

    def test_an_ssh_key_of_that_name_that_is_not_switchboards_is_left_alone(self):
        self.laid_out()
        self.put('.ssh/switchboard_ed25519')
        self.put('.ssh/switchboard_ed25519.pub', text=MINE)
        self.uninstall('--purge', '--yes')
        self.assertEqual(self.files(), ['.ssh/switchboard_ed25519', '.ssh/switchboard_ed25519.pub'])


class OneFolderTest(WholeTest):
    """The same on a disk where Switchboard and switchboard are one folder: a Mac's, and some that Linux uses. The app's
    names are spelled so that they lead to the server's folders, on any disk."""

    def setUp(self):
        super().setUp()
        for d in ('.config', '.local/share', '.local/bin', 'Library/Logs'):
            (self.home / d / 'x').mkdir(parents=True)

    def list_in(self, d):
        text = (ROOT / 'server' / 'leftovers.py').read_text(encoding='utf-8')
        (d / 'leftovers.py').write_text(text.replace("'Switchboard'", "'x/../switchboard'"), encoding='utf-8')

    def put(self, *paths, text='x'):
        super().put(*(re.sub(r'^(\.config|Library/Logs)/Switchboard/', r'\1/switchboard/', p) for p in paths), text=text)


class NeverWholeTest(unittest.TestCase):
    """drop() keeps a folder that has the home computer's backups, settings or history in it, whatever asked for it."""

    def setUp(self):
        self.home = Path(tempfile.mkdtemp(prefix='sb-drop-')).resolve()
        self.addCleanup(shutil.rmtree, self.home, True)
        self.p = leftovers.Places(leftovers.LINUX, self.home, {})
        for d in (self.p.cfg, self.p.share):
            d.mkdir(parents=True)
            (d / 'mine').write_text('x')

    def drop(self, path):
        out = io.StringIO()
        leftovers.Sweep(self.p, None, None, out).drop(path, 'a thing')
        return out.getvalue()

    def test_windows_cache_preview_and_purge_are_selective(self):
        p = leftovers.Places(leftovers.WINDOWS, self.home, {'LOCALAPPDATA': str(self.home)})
        sweep = leftovers.Sweep(p, mock.Mock(purge=False), None, io.StringIO())
        cache = self.home / 'Switchboard' / 'cache'
        cache.mkdir(parents=True)
        board, folders = cache / 'sessions.json', cache / 'folders.json'
        board.write_text('{"v":1,"fetched_at":1,"base":"local","data":{"machines":[]}}')
        folders.write_text('{"machines":{"a":{"root":null,"tree":{},"recent":[],"fetched_at":1}}}')
        other = cache / 'notes'
        other.write_text('keep')
        sweep.windows_cache()
        self.assertTrue(board.exists() and folders.exists())
        sweep.a.purge = True
        sweep.windows_cache()
        self.assertFalse(board.exists() or folders.exists())
        board.write_text('{"v":1,"fetched_at":"mine","base":"local","data":{"machines":[]}}')
        folders.write_text('{"machines":{"a":{"root":null,"tree":{},"recent":"mine","fetched_at":1}}}')
        sweep.windows_cache()
        self.assertTrue(board.exists() and folders.exists())
        folders.unlink()
        board.write_text('{"mine":1}')
        folders.mkdir()
        sweep.windows_cache()
        self.assertTrue(board.exists() and folders.is_dir() and other.exists())

    @unittest.skipIf(os.name == 'nt', 'needs links')
    def test_windows_cache_does_not_follow_a_linked_parent(self):
        p = leftovers.Places(leftovers.WINDOWS, self.home, {'LOCALAPPDATA': str(self.home)})
        (self.home / 'Switchboard').symlink_to(self.p.share)
        cache = self.p.share / 'cache'
        cache.mkdir()
        board = cache / 'sessions.json'
        board.write_text('{"v":1,"fetched_at":1,"base":"local","data":{"machines":[]}}')
        leftovers.Sweep(p, mock.Mock(purge=True), None, io.StringIO()).windows_cache()
        self.assertTrue(board.exists())

    def test_a_folder_with_what_must_stay_in_it(self):
        backups = self.home / 'other'
        (backups / 'home-backup').mkdir(parents=True)
        for d in (backups, self.p.share, self.p.cfg, self.home / '.local', self.home / '.config', self.home):
            with self.subTest(d):
                self.assertRegex(self.drop(d), r'^left\t.*a thing, which was not removed: ')
                self.assertTrue(d.is_dir() and (self.p.share / 'mine').exists() and (self.p.cfg / 'mine').exists())

    @unittest.skipIf(os.name == 'nt', 'needs links')
    def test_settings_that_are_a_link_to_a_place_inside_it(self):
        app = self.home / '.cache' / 'switchboard'
        app.mkdir(parents=True)
        self.p.cfg.rename(app / 'cfg')
        self.p.cfg.symlink_to(app / 'cfg')
        self.assertIn('was not removed', self.drop(app))
        self.assertTrue((self.p.cfg / 'mine').exists())
        # a link by itself is nobody's folder: it goes, and what it leads to stays
        link = self.home / 'link'
        link.symlink_to(self.p.share)
        self.assertRegex(self.drop(link), r'^removed\t')
        self.assertTrue((self.p.share / 'mine').exists() and not link.is_symlink())

    def test_a_folder_that_cannot_be_told_apart_is_kept_and_named(self):
        app = self.home / '.local' / 'share' / 'app of its own'
        app.mkdir()
        with mock.patch.object(os.path, 'samefile', side_effect=PermissionError(13, 'Permission denied')):
            self.assertIn('was not removed', self.drop(app))
        self.assertTrue(app.is_dir())
        self.assertRegex(self.drop(app), r'^removed\t')


class FromInsideTest(Home):
    """Run in a terminal Switchboard opened: on Linux, stopping the service it runs under ends it there."""

    def test_the_node_is_stopped_after_all_the_rest_and_the_list(self):
        self.laid_out()
        code, out = self.uninstall('--purge', '--yes', FAKE_ENDS_WITH_NODE='1')
        self.assertNotEqual(code, 0, 'it was ended there')
        self.assertEqual(self.files(), [], out)
        self.assertIn('the server, its hub, its downloads', out)
        self.assertIn('Last, switchboard-node', out)

    def test_under_the_hub_the_hub_is_last(self):
        self.laid_out()
        group = self.tmp / 'cgroup'
        group.write_text('0::/user.slice/app.slice/switchboard-hub.service\n')
        code, out = self.uninstall('--purge', '--yes', FAKE_ENDS_WITH_HUB='1', SWITCHBOARD_CGROUP=str(group))
        self.assertNotEqual(code, 0, 'it was ended there')
        self.assertIn('node uninstall --purge', self.log.read_text())
        self.assertEqual([f for f in self.files() if 'share/switchboard/run' not in f], [], out)

    def test_a_second_run_finishes_one_that_was_stopped_halfway(self):
        self.laid_out()
        code, out = self.uninstall('--purge', '--yes', FAKE_ENDS_WITH_HUB='1')
        self.assertNotEqual(code, 0)
        self.assertTrue((self.bin / 'switchboard-node').exists() and (self.bin / 'switchboard').exists(), self.files())
        code, out = self.uninstall('--purge', '--yes')
        self.assertEqual((code, self.files()), (0, []), out)
        self.assertIn('Nothing of Switchboard is left on this computer.', out)


class SameListTest(Home):
    def test_the_installers_own_uninstall_names_the_same_places(self):
        self.laid_out()
        self.put('.claude/switchboard/queue/a', '.claude/settings.json', '.claude/settings.json.bak-sb-20261201-101010',
                 '.cache/switchboard/a', '.codex-work/auth.json')
        code, one = self.run_script(scripts.INSTALL / 'install-server.sh', '--uninstall', '--plain')
        self.assertEqual(code, 0, one)
        self.laid_out()
        code, two = self.uninstall('--yes')
        self.assertEqual(code, 0, two)
        rows = lambda s: [ln for ln in s.split('Left on this computer:\n')[1].splitlines() if re.match(r'  ~', ln)]
        self.assertEqual(rows(one), rows(two))
        self.assertEqual(len(rows(one)), 6, one)


@unittest.skipIf(not hasattr(os, 'geteuid') or os.geteuid() == 0, 'needs folders that cannot be read')
class UntoldTest(Home):
    """A check that could not be made is never read as "nothing there": what it was about is kept and named."""

    def sweep(self, *args, system='linux', what='sweep', **env):
        r = subprocess.run([sys.executable, str(ROOT / 'server' / 'leftovers.py'), what, '--os', system, *args], stdin=subprocess.DEVNULL,
                           capture_output=True, text=True, env=dict(self.env, **env), timeout=90)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout

    def closed(self, path, mode=0):
        p = self.home / path
        p.chmod(mode)
        self.addCleanup(lambda: p.exists() and p.chmod(0o755))

    def chats(self, tmux):
        self.put('.claude/switchboard/codex/tmux.sock', '.claude/switchboard/codex/runs/a', '.claude/switchboard/secrets.json')
        return dict(SB_TMUX_EXE=str(self.shim('tmux', '#!/bin/sh\n' + tmux) if tmux else self.tmp / 'no-tmux'))

    def test_codex_chats_that_could_not_be_counted_keep_the_helpers_files(self):
        for tmux, why in ((None, 'tmux was not found'), ('echo "error connecting to x (Permission denied)" >&2; exit 1\n', 'could not connect')):
            with self.subTest(why):
                self.laid_out()
                code, out = self.uninstall('--purge', '--yes', **self.chats(tmux))
                self.assertEqual([f for f in self.files() if f.startswith('.claude/switchboard')],
                                 ['.claude/switchboard/codex/runs/a', '.claude/switchboard/codex/tmux.sock', '.claude/switchboard/secrets.json'], out)
                left = out.split('Left on this computer:')[1]
                self.assertRegex(left, r"~/\.claude/switchboard  the helper's own files\. Codex chats may still be running here.*" + why)
                self.assertIn('~/.claude/switchboard/secrets.json  account and tool keys', left)
                self.assertNotIn('Nothing of Switchboard is left', out)

    def test_a_running_codex_chat_keeps_the_helper_and_its_python(self):
        """Its wrapper is sb.py, waiting for Codex, and so is every hook: they run on Switchboard's own Python."""
        yes, no, untold = 'echo one\n', 'echo "no server running on x" >&2; exit 1\n', None
        for args, tmux, kept in ((['--purge'], yes, True), (['--purge'], untold, True), ([], yes, True), ([], untold, True), (['--purge'], no, False)):
            with self.subTest(args=args, tmux=tmux):
                self.laid_out()
                self.put('.claude/switchboard/sb.py', text='import sys\nassert sys.argv[1] == "uninstall"\n')
                py = self.share / 'python' / 'bin' / 'python3'
                py.parent.mkdir(parents=True, exist_ok=True)
                py.unlink(missing_ok=True)
                py.symlink_to(sys.executable)
                code, out = self.uninstall('--yes', *args, **self.chats(tmux))
                self.assertEqual(((self.claude / 'switchboard' / 'sb.py').exists(), py.exists()), (kept, kept), out)
                self.assertFalse((self.bin / 'switchboard').exists())
                self.assertIn('are out of Claude Code', out.split('Left on this computer:')[0])
                self.assertEqual('Codex chats started from Switchboard' in out, kept, out)
                self.assertNotIn('Run this again', out)  # this very run removed the command
                if kept:
                    left = out.split('Left on this computer:')[1]
                    self.assertRegex(left, r"~/\.local/share/switchboard/python  Switchboard's own Python, .*Codex chats.*delete this folder")
                    self.assertNotIn('Still here:', out)

    def test_a_helper_still_in_claude_code_keeps_the_copies_and_says_how_to_take_it_out(self):
        self.laid_out()
        self.put('.claude/switchboard/sb.py', text='raise SystemExit("no")\n')
        self.put('.claude/settings.json', '.claude/settings.json.bak-sb-20260101-000000', '.local/share/switchboard/python/x', text='{}')
        code, out = self.uninstall('--purge', '--yes', **self.chats('echo one\n'))
        self.assertTrue((self.claude / 'settings.json.bak-sb-20260101-000000').exists(), out)
        left = out.split('Left on this computer:')[1]
        self.assertRegex(left, r'Its hooks may still be in Claude Code\. To try again, run: ".*" ".*/sb\.py" uninstall')
        self.assertNotIn('delete this folder', left)

    def test_the_ssh_line_of_a_helper_in_a_folder_with_a_space_is_known(self):
        for run in (r'\"C:/a b/py.exe\" \"C:/a b/sb.py\" rpc', "& 'C:/a b/py.exe' 'C:/a b/sb.py' rpc", r"'/a \"b/py' '/a \"b/sb.py' rpc",
                    r'C:\x\py.exe C:\x\sb.py rpc'):
            line = f'command="{run}",no-port-forwarding ssh-ed25519 AAAA switchboard@studio\n'
            self.assertTrue(leftovers.AUTHORIZED.fullmatch(line), line)
        self.assertFalse(leftovers.AUTHORIZED.fullmatch('command="/x/sb.py rpc; other" ssh-ed25519 AAAA switchboard@studio\n'))

    def test_known_hosts_is_named_only_when_it_is_there(self):
        self.laid_out()
        self.put('.ssh/switchboard_ed25519', text='key')
        self.put('.ssh/switchboard_ed25519.pub', text='ssh-ed25519 AAAA switchboard@studio\n')
        code, out = self.uninstall('--purge', '--yes')
        self.assertFalse((self.home / '.ssh/switchboard_ed25519').exists(), out)
        self.assertNotIn('known_hosts', out)

    def test_only_tmux_saying_it_has_no_server_means_no_codex_chats(self):
        env = self.chats('echo "no server running on x" >&2; exit 1\n')
        out = self.sweep('--purge', '--keys', **env)
        self.assertFalse((self.claude / 'switchboard').exists(), out)
        out = self.sweep('--purge', '--keys', **self.chats('echo one; echo two\n'))
        self.assertIn('2 Codex chats still running', out)
        self.assertTrue((self.claude / 'switchboard' / 'codex' / 'tmux.sock').exists())

    def test_a_tmux_that_does_not_answer_is_not_no_chats(self):
        places = leftovers.Places('linux', self.home, self.chats('exit 0\n'))
        with mock.patch.object(leftovers.subprocess, 'run', side_effect=subprocess.TimeoutExpired('tmux', 30)):
            self.assertEqual(leftovers.codex_chats(places), (None, 'tmux did not answer'))

    def test_tmux_is_looked_for_where_the_helper_looks(self):
        self.assertEqual({d + '/tmux' for d in leftovers.TMUX_PLACES},
                         set(re.findall(r"'(/[\w/]+/tmux)'", (ROOT / 'agent' / 'sb.py').read_text(encoding='utf-8'))))
        self.chats(None)
        exe = self.shim('tmux', '#!/bin/sh\necho one\n')
        with mock.patch.object(leftovers.shutil, 'which', return_value=None), mock.patch.object(leftovers, 'TMUX_PLACES', (str(exe.parent),)):
            self.assertEqual(leftovers.codex_chats(leftovers.Places('linux', self.home, {})), (1, ''))

    def test_keep_concurrent_edits_and_unowned_temp(self):
        self.put('.ssh/authorized_keys', text=MINE + LINE)
        places = leftovers.Places('linux', self.home, {})
        found = leftovers.authorized(places)
        f = self.home / '.ssh' / 'authorized_keys'
        tmp = f.with_name(f'authorized_keys.{os.getpid()}.tmp')
        tmp.write_text('other')
        self.assertFalse(leftovers.drop_authorized(places, found))
        self.assertEqual(tmp.read_text(), 'other')
        tmp.unlink()
        f.write_text(MINE + LINE + '# new')
        self.assertFalse(leftovers.drop_authorized(places, found))
        self.assertTrue(f.read_text().endswith('# new'))

    def test_a_linked_or_unreadable_authorized_keys_is_named(self):
        self.laid_out()
        self.put('dotfiles/keys', text=MINE + LINE)
        (self.home / '.ssh').mkdir()
        f = self.home / '.ssh' / 'authorized_keys'
        f.symlink_to(self.home / 'dotfiles' / 'keys')
        code, out = self.uninstall('--purge', '--yes')
        self.assertIn('~/.ssh/authorized_keys  the line that lets a Switchboard server in over ssh. It was not changed: this file is a link', out)
        self.assertNotIn('Nothing of Switchboard is left', out)
        self.assertEqual((f.is_symlink(), f.read_text()), (True, MINE + LINE))
        self.put('dotfiles/keys', text=MINE)
        self.assertNotIn('authorized_keys', self.sweep('--purge', '--keys'))
        f.unlink()
        self.put('.ssh/authorized_keys', text=LINE)
        self.closed('.ssh/authorized_keys')
        self.assertIn('~/.ssh/authorized_keys  may have the line that lets a Switchboard server in', self.sweep('--purge', '--keys'))
        self.assertNotIn('authorized_keys', self.sweep(what='keys'))

    def test_an_ssh_key_whose_public_half_does_not_say_is_kept_and_named(self):
        self.put('.ssh/switchboard_ed25519')
        out = self.sweep('--purge', '--keys')
        self.assertIn('left\t~/.ssh/switchboard_ed25519  may be the ssh key', out)
        self.assertTrue((self.home / '.ssh' / 'switchboard_ed25519').exists())

    def test_folders_that_could_not_be_read_are_named(self):
        self.put('.config/switchboard/server.json', '.local/share/switchboard/history.jsonl', '.cache/switchboard/a', '.claude/x')
        for d in ('.config/switchboard', '.local/share/switchboard', '.cache', '.claude'):
            self.closed(d)
        for args in ((), ('--purge', '--keys')):
            out = self.sweep(*args)
            for line in ('~/.config/switchboard  settings and keys', '~/.local/share/switchboard  history and logs', '~/.cache/switchboard  downloaded',
                         "~/.claude  may have copies of Claude Code's own files"):
                self.assertIn('left\t' + line, out)

    def test_purge_preserves_personal_budgets_even_with_valid_account_names(self):
        personal = '{"daily":20,"rent":900}'
        self.put('.config/switchboard/budget.personal.json', '.config/switchboard/budget.2026.json.bak', text=personal)
        self.put('.config/switchboard/budget.work.json.bak', text=BUDGET)
        out = self.sweep('--purge')
        for name in ('budget.personal.json', 'budget.2026.json.bak'):
            self.assertEqual((self.cfg / name).read_text(), personal, out)
            self.assertIn(name, out)
        self.assertFalse((self.cfg / 'budget.work.json.bak').exists(), out)

    def test_settings_purge_keeps_lookalikes_and_directories(self):
        self.put('.config/switchboard/budget.work-2.json', text=BUDGET)
        self.put('.config/switchboard/home-move.json',
                 '.config/switchboard/budgeting.json', '.config/switchboard/home-notes.json',
                 '.config/switchboard/projects.json/notes')
        out = self.sweep('--purge')
        for name in ('budget.work-2.json', 'home-move.json'):
            self.assertFalse((self.cfg / name).exists(), out)
        for name in ('budgeting.json', 'home-notes.json', 'projects.json/notes'):
            self.assertTrue((self.cfg / name).exists(), out)
            self.assertIn(name.split('/')[0], out)

    def test_folders_that_are_links_are_named(self):
        self.put('real/cfg/server.json', 'real/claude/settings.json.bak-sb-20261201-101010', 'real/claude/settings.json')
        (self.home / '.config').mkdir()
        (self.home / '.config' / 'switchboard').symlink_to(self.home / 'real' / 'cfg')
        self.claude.symlink_to(self.home / 'real' / 'claude')
        out = self.sweep('--purge', '--keys')
        self.assertIn('left\t~/.config/switchboard  settings and keys, which could not be checked: it is a link', out)
        self.assertRegex(out, r"left\t~/\.claude  copies of .*settings\.json\.bak-sb-20261201-101010\. This folder is a link")
        self.assertEqual(len([f for f in self.files() if f.startswith('real/')]), 3)

    def test_a_list_of_accounts_that_could_not_be_read_is_kept_and_named(self):
        self.put('.claude/switchboard/accounts.json', text='{"accounts": [')
        self.put('.claude/switchboard/queue/a')
        out = self.sweep('--purge', '--keys')
        self.assertIn('left\t~/.claude/switchboard/accounts.json  the list of accounts you added, which could not be read', out)
        self.assertEqual(self.files(), ['.claude/switchboard/accounts.json'])

    def test_a_key_store_that_could_not_be_asked_is_named(self):
        said = 'could not be asked for keys saved'
        self.shim('cmdkey', '#!/bin/sh\nexit 1\n')
        self.shim('netsh', '#!/bin/sh\nexit 1\n')
        self.assertIn(said, self.sweep('--purge', '--keys', system='windows'))
        self.shim('cmdkey', '#!/bin/sh\nexit 0\n')
        self.assertNotIn(said, self.sweep('--purge', '--keys', system='windows'))
        self.shim('security', '#!/bin/sh\nexit 51\n')
        self.assertIn(said, self.sweep('--purge', '--keys', system='mac'))
        bus = dict(DBUS_SESSION_BUS_ADDRESS='unix:path=/nonexistent')
        self.shim('secret-tool', '#!/bin/sh\necho "secret-tool: Cannot connect" >&2\nexit 1\n')
        self.assertIn(said, self.sweep('--purge', '--keys', **bus))
        self.shim('secret-tool', '#!/bin/sh\nexit 1\n')
        self.assertNotIn(said, self.sweep('--purge', '--keys', **bus))

    def test_a_keyring_with_no_tool_to_ask_it_is_named(self):
        with mock.patch.object(leftovers, 'program', return_value=None), mock.patch.object(leftovers.Path, 'home', return_value=self.home):
            self.assertIs(leftovers.Store('linux').any(), False)
            self.put('.local/share/keyrings/login.keyring')
            self.assertIsNone(leftovers.Store('linux').any())

    def test_a_firewall_and_a_linger_that_could_not_be_asked(self):
        with mock.patch.object(leftovers, 'run', return_value=None):
            out = io.StringIO()
            leftovers.Sweep(leftovers.Places('windows', self.home, {}), None, None, out).system()
        self.assertIn('Windows Firewall could not be asked', out.getvalue())
        for there in (True, False):
            with mock.patch.object(leftovers, 'ask', return_value=None), mock.patch.object(leftovers, 'there', return_value=there):
                self.assertEqual(leftovers.lingers(), there)

    def test_a_node_that_cannot_be_run_is_named(self):
        self.laid_out()
        (self.bin / 'switchboard-node').chmod(0o644)
        code, out = self.uninstall('--purge', '--yes')
        self.assertIn('~/.local/bin/switchboard-node  could not be run to remove itself', out)
        self.assertNotIn('Nothing of Switchboard is left', out)


class ListTest(unittest.TestCase):
    """The list has every name the programs write."""

    def test_every_settings_file_the_server_and_setup_write_is_on_it(self):
        names = set()
        for f in [*(ROOT / 'server').glob('*.py'), ROOT / 'scripts' / 'install' / 'setup.py']:
            for n in ast.walk(ast.parse(f.read_text(encoding='utf-8'))):
                if isinstance(n, ast.BinOp) and isinstance(n.op, ast.Div) and isinstance(n.right, ast.Constant) and isinstance(n.right.value, str):
                    where = ast.unparse(n.left)
                    if re.search(r'(^|\.|\()(cfg_dir|CFG)\)?$', where) and re.search(r'\.(json|key)$', n.right.value):
                        names.add(n.right.value)
        self.assertGreater(len(names), 8, names)
        self.assertEqual([n for n in sorted(names) if not leftovers.SETTINGS.fullmatch(n)], [])

    def test_every_file_the_node_keeps_beside_node_json_is_on_it(self):
        src = ROOT / 'native' / 'crates' / 'sb-node' / 'src'
        keys, home = (src / 'keys.rs').read_text(encoding='utf-8'), (src / 'home.rs').read_text(encoding='utf-8')
        names = set(re.findall(r'config\.with_file_name\("([^"]+)"\)', keys)) | set(re.findall(r'const \w+: &str = "([\w.-]+\.(?:json|lock|key[\w.]*))"', home))
        self.assertIn('device.key', names)
        names |= set(re.findall(r"'(home-[a-z]+\.lock)'", (ROOT / 'server' / 'homestate.py').read_text(encoding='utf-8')))
        step = re.search(r'const STEP: &str = "([^"]+)"', (src / 'unit.rs').read_text(encoding='utf-8')).group(1)
        names.add(f'{step}4711')  # (left by a step of the home computer that was killed)
        self.assertEqual([n for n in sorted(names) if not leftovers.SETTINGS.fullmatch(n)], [])

    def test_copies_and_files_of_ones_own(self):
        for n in ('server.json.bak', 'fleet.json.bad-20261201-101010', '.fleet.json.812.tmp', 'caps.json.12.3456.tmp', 'node-port.json', 'node-port.json.812.3.tmp', 'device.key.home', 'budget.work.json'):
            self.assertTrue(leftovers.SETTINGS.fullmatch(n), n)
        for n in ('build-hosts.env', 'update-key.pem', 'public-denylist.txt', 'AuthKey_ABC.p8', 'my.json', 'server.json.mine', 'config.json'):
            self.assertFalse(leftovers.SETTINGS.fullmatch(n), n)

    def test_the_apps_folders_have_the_apps_id(self):
        self.assertIn(f'desktop_id = "{leftovers.APP_ID}"', (ROOT / 'branding.toml').read_text(encoding='utf-8'))


PS_STUBS = r'''
$ErrorActionPreference = 'Stop'
# A logon task as install-server.ps1 writes it: an apostrophe in a path is &apos; there.
function global:FakeTask([string]$at) {
  $vbs = [Security.SecurityElement]::Escape("$at\SwitchboardServer.vbs")
  '<?xml version="1.0" encoding="UTF-16"?>'
  '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">'
  "  <Actions Context=""Author""><Exec><Command>wscript.exe</Command><Arguments>&quot;$vbs&quot;</Arguments></Exec></Actions>"
  '</Task>' }
function global:schtasks { "schtasks $args" | Add-Content $env:FAKE_LOG; $global:LASTEXITCODE = 0
  if ($args -contains 'CSV') { if ($env:FAKE_TASK_STAYS) { '"\SwitchboardHub","N/A","Ready"' }; if ($env:FAKE_TASK_FAILS) { $global:LASTEXITCODE = 1 } }
  if ($args -contains '/XML') { $at = if ($env:FAKE_TASK_COM) { '??' } else { $env:FAKE_TASK_BASE }; ''; FakeTask $at }
  if ($args -contains '/Delete' -and $env:FAKE_DELETE_FAILS) {  # Windows PowerShell 5 stops at what a program prints as an error, unless it's told to go on
    if ($ErrorActionPreference -eq 'Stop') { throw 'ERROR: Access is denied.' }; $global:LASTEXITCODE = 1 } }
function global:New-Object([string]$TypeName, $ArgumentList, [string]$ComObject) {
  if (-not $ComObject) { return Microsoft.PowerShell.Utility\New-Object $TypeName -ArgumentList $ArgumentList }
  if (-not $env:FAKE_TASK_COM) { throw 'no such class' }
  $o = [pscustomobject]@{ Xml = (FakeTask $env:FAKE_TASK_BASE) -join "`r`n" }
  $o | Add-Member ScriptMethod Connect { }
  $o | Add-Member ScriptMethod GetFolder { param($p) $this }
  $o | Add-Member ScriptMethod GetTask { param($p) $this }
  return $o }
function global:Get-CimInstance { }
function global:netsh { $global:LASTEXITCODE = 1 }
if ($env:SCRIPT -like '*install-server.ps1') { & $env:SCRIPT -Uninstall } else { & $env:SCRIPT uninstall @args }
'''


@unittest.skipIf(os.name == 'nt' or not shutil.which('pwsh'), 'needs PowerShell')
class WindowsTest(unittest.TestCase):
    """switchboard.ps1 with stand-ins for what only Windows has. On this computer `\\` in a path reads as `/`."""

    def setUp(self):
        import tempfile
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-ps-')).resolve()
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.local, self.me = self.tmp / 'local', self.tmp / 'me'
        self.real, self.other = self.local / 'Switchboard', self.tmp / 'beside'
        for base in (self.real, self.other):
            for f in ('app/server/server.py', 'logs/server.log', 'SwitchboardServer.vbs', 'python.txt'):
                (base / f).parent.mkdir(parents=True, exist_ok=True)
                (base / f).write_text(sys.executable + '\n' if f == 'python.txt' else 'x')
            shutil.copy(ROOT / 'server' / 'leftovers.py', base / 'app' / 'server')
            shutil.copy(scripts.INSTALL / 'switchboard.ps1', base)
        self.fake = self.tmp / 'fake'
        self.fake.mkdir()
        for name, code in (('cmdkey', 0), ('netsh', 1)):  # (what leftovers.py asks: no saved keys, no rule)
            (self.fake / name).write_text(f'#!/bin/sh\nexit {code}\n')
            (self.fake / name).chmod(0o755)
        (self.other / 'by-hand.txt').write_text('x')
        (self.other / 'holiday.jpg').write_text('x')
        for f in ('.config/switchboard/server.json', '.config/switchboard/node-port.json', '.config/switchboard/node-port.json.812.3.tmp',
                  '.local/share/switchboard/history.jsonl', '.claude/switchboard/sb.py'):
            (self.me / f).parent.mkdir(parents=True, exist_ok=True)
            (self.me / f).write_text('import sys\n' if f.endswith('.py') else 'x')

    def ps(self, base, *args, tasks=None, custom=True, script=None, **more):
        run = self.tmp / 'run.ps1'
        run.write_text(PS_STUBS)
        env = dict(PATH=f'{self.fake}:{os.environ["PATH"]}', HOME=str(self.me), USERPROFILE=str(self.me), LOCALAPPDATA=str(self.local), APPDATA=str(self.tmp / 'roam'),
                   ProgramData=str(self.tmp / 'pd'), FAKE_LOG=str(self.tmp / 'calls.log'), SCRIPT=str(script or base / 'switchboard.ps1'),
                   FAKE_TASK_BASE=str(tasks or self.real), POWERSHELL_TELEMETRY_OPTOUT='1', DOTNET_SYSTEM_GLOBALIZATION_INVARIANT='1')
        env.update(more)
        if custom:
            env['SWITCHBOARD_BASE'] = str(base)
        r = subprocess.run(['pwsh', '-NoProfile', '-File', str(run), *args], stdin=subprocess.DEVNULL, capture_output=True, text=True,
                           env=env, cwd=str(self.tmp), timeout=120)
        log = self.tmp / 'calls.log'
        return r.returncode, r.stdout + r.stderr, log.read_text() if log.exists() else ''

    def test_a_server_beside_the_real_one_removes_only_its_own_folder(self):
        code, out, calls = self.ps(self.other, '--purge', '--yes')
        self.assertEqual(code, 0, out)
        self.assertEqual([p.name for p in self.other.iterdir()], ['holiday.jpg'], out)
        self.assertNotIn('/Delete', calls)
        for f in (self.real / 'app/server/server.py', self.me / '.config/switchboard/server.json', self.me / '.local/share/switchboard/history.jsonl',
                  self.me / '.claude/switchboard/sb.py'):
            self.assertTrue(f.exists(), f)

    def test_the_command_in_a_servers_own_folder_is_for_that_server(self):
        """Run from there with nothing set, it took the usual folder: the other server."""
        code, out, calls = self.ps(self.other, '--yes', custom=False)
        self.assertEqual(code, 0, out)
        self.assertEqual([p.name for p in self.other.iterdir()], ['holiday.jpg'], out)
        self.assertTrue((self.real / 'app/server/server.py').exists(), out)
        self.assertNotIn('/Delete', calls)

    def test_a_server_with_logon_tasks_in_a_folder_of_its_own_is_the_one_its_command_removes(self):
        """No by-hand.txt there, and the tasks start this one. The usual folder has a server too, so what they share stays."""
        (self.other / 'by-hand.txt').unlink()
        code, out, calls = self.ps(self.other, '--purge', '--yes', custom=False, tasks=self.other)
        self.assertEqual(code, 0, out)
        self.assertEqual([p.name for p in self.other.iterdir()], ['holiday.jpg'], out)
        self.assertEqual(calls.count('/Delete'), 3, calls)
        for f in (self.real / 'app/server/server.py', self.me / '.config/switchboard/server.json', self.me / '.claude/switchboard/sb.py'):
            self.assertTrue(f.exists(), f)

    def test_the_only_server_goes_whole_from_a_folder_of_its_own(self):
        (self.other / 'by-hand.txt').unlink()
        shutil.rmtree(self.real)
        code, out, calls = self.ps(self.other, '--purge', '--yes', custom=False, tasks=self.other)
        self.assertEqual([p.name for p in self.other.iterdir()], ['holiday.jpg'], out)
        self.assertFalse((self.me / '.config/switchboard/server.json').exists(), out)

    def test_a_command_that_cannot_tell_which_server_asks(self):
        alone = self.tmp / 'alone'
        alone.mkdir()
        shutil.copy(scripts.INSTALL / 'switchboard.ps1', alone)
        code, out, calls = self.ps(alone, '--purge', '--yes', custom=False)
        self.assertIn('SWITCHBOARD_BASE', out)
        self.assertNotIn('/Delete', calls)
        self.assertTrue((self.real / 'app/server/server.py').exists())

    def test_purge_keeps_the_home_computers_backups(self):
        f = self.me / '.local/share/switchboard/home-backup/a.sbk'
        f.parent.mkdir()
        f.write_text('sealed')
        code, out, calls = self.ps(self.real, '--purge', '--yes', custom=False)
        self.assertTrue(f.exists(), out)
        self.assertRegex(out, r'home-backup  backups of the home computer')

    def test_uninstall_through_link_to_usual_folder_is_not_treated_as_second_server(self):
        # Reaching the usual folder via a symlink/junction (even with by-hand.txt) is still the usual server (#519)
        (self.real / 'by-hand.txt').write_text('x')
        link = self.tmp / 'link-to-usual'
        os.symlink(self.real, link, target_is_directory=True)
        code, out, calls = self.ps(link, '--purge', '--yes', custom=False)
        self.assertEqual(code, 0, out)
        self.assertNotIn('other Switchboard uses them', out)
        self.assertFalse((self.me / '.config/switchboard/server.json').exists(), out)
        self.assertFalse((self.me / '.claude/switchboard/sb.py').exists(), out)

    def test_the_real_one_goes_whole(self):
        code, out, calls = self.ps(self.real, '--purge', '--yes', custom=False)
        self.assertEqual(code, 0, out)
        self.assertFalse(self.real.exists(), out)
        self.assertEqual(calls.count('/Delete'), 3, calls)
        self.assertEqual([p for p in self.me.rglob('*') if p.is_file() and 'powershell' not in p.parts], [], out)
        self.assertIn('Nothing of Switchboard is left on this PC.', out)
        self.assertTrue((self.other / 'app/server/server.py').exists())

    def test_a_logon_task_that_stays_or_could_not_be_looked_for_is_named(self):
        for env, words in (({'FAKE_TASK_STAYS': '1'}, 'the logon task SwitchboardHub, which could not be removed. Remove it in Task Scheduler.'), ({'FAKE_TASK_FAILS': '1'}, 'the logon task SwitchboardHub may still')):
            with self.subTest(words):
                code, out, calls = self.ps(self.real, '--purge', '--yes', custom=False, **env)
                self.assertIn(words, out)
                self.assertNotIn('Nothing of Switchboard is left', out)
                if 'FAKE_TASK_STAYS' in env:
                    self.assertIn('the logon tasks SwitchboardServer, SwitchboardDownloads', out.split('Left on this PC')[0])
                    self.assertNotIn('SwitchboardHub', out.split('Left on this PC')[0])
                self.tearDown(); self.setUp()

    def test_a_logon_task_that_cannot_be_deleted_does_not_stop_it_halfway(self):
        for script in (None, scripts.INSTALL / 'install-server.ps1'):
            with self.subTest(script=script):
                code, out, calls = self.ps(self.real, '--yes', custom=False, script=script, FAKE_DELETE_FAILS='1', FAKE_TASK_STAYS='1')
                self.assertEqual((code, calls.count('/Delete')), (0, 3), out)
                self.assertIn('Switchboard is removed from this PC.', out)
                self.assertIn('the logon task SwitchboardHub', out)
                self.assertFalse((self.real / 'app').exists(), out)
                self.tearDown(); self.setUp()

    def test_logon_tasks_are_known_in_a_folder_whose_letters_schtasks_cannot_print(self):
        for script in (None, scripts.INSTALL / 'install-server.ps1'):
            with self.subTest(script=script):
                code, out, calls = self.ps(self.real, '--yes', custom=False, script=script, FAKE_TASK_COM='1')
                self.assertEqual((code, calls.count('/Delete')), (0, 3), out)
                self.tearDown(); self.setUp()

    def test_logon_tasks_are_known_in_a_folder_with_an_apostrophe_in_its_name(self):
        for script in (None, scripts.INSTALL / 'install-server.ps1'):
            for com in ('', '1'):
                with self.subTest(script=script, com=com):
                    odd = self.tmp / "O'Brien & co"
                    self.local.rename(odd)
                    self.local, self.real = odd, odd / 'Switchboard'
                    code, out, calls = self.ps(self.real, '--yes', custom=False, script=script, FAKE_TASK_COM=com)
                    self.assertEqual((code, calls.count('/Delete')), (0, 3), out)
                    self.assertNotIn('starts something else', out)
                    self.tearDown(); self.setUp()

    def test_the_installers_uninstall_names_a_task_that_is_not_its_own(self):
        code, out, calls = self.ps(self.real, custom=False, script=scripts.INSTALL / 'install-server.ps1', tasks=self.other)
        self.assertNotIn('/Delete', calls)
        self.assertIn('the logon task SwitchboardHub, which starts something else', out)

    def test_an_updates_own_folders_go_too(self):
        for f in ('old/app/x', 'new/app/x', 'bad/app/x'):
            (self.other / f).parent.mkdir(parents=True)
            (self.other / f).write_text('x')
        code, out, calls = self.ps(self.other, '--yes')
        self.assertEqual([p.name for p in self.other.iterdir()], ['holiday.jpg'], out)

    def test_a_helper_that_stays_keeps_the_copies(self):
        copy = self.me / '.claude' / 'settings.json.bak-sb-20260101-000000'
        copy.write_text('{}')
        (self.me / '.claude' / 'settings.json').write_text('{}')
        (self.me / '.claude/switchboard/sb.py').write_text('import sys\nprint("a folder")\nraise SystemExit(1)\n')
        code, out, calls = self.ps(self.real, '--purge', '--yes', custom=False)
        self.assertTrue(copy.exists(), out)
        self.assertRegex(out, r'out of Claude Code: a folder\. Its hooks may still be in Claude Code\. To try again, run: ".*" ".*sb\.py" uninstall')

    def test_no_program_can_stop_these_scripts_with_a_printed_error(self):
        """Read, not run: Windows PowerShell 5 ends the script at `2>` when a program prints an error. Quietly doesn't."""
        for name in ('install-server.ps1', 'switchboard.ps1', 'install-agent.ps1'):
            script = (scripts.INSTALL / name).read_text()
            if name == 'install-server.ps1':
                ctl = script.split('function Ctl-Out(', 1)[1].split('\n}', 1)[0]
                before, after = ctl.split('-File $controller @a 2>&1')
                self.assertIn("$old = $ErrorActionPreference; $ErrorActionPreference = 'Continue'", before)
                self.assertIn('$ErrorActionPreference = $old', after)
            for line in script.splitlines():
                # (a Launcher line, and one with >>, is text for cmd.exe)
                if re.search(r' 2>(\$null|&1)', line) and '>> ""$log""' not in line and not line.strip().startswith('Launcher ') and '& $exe @a' not in line and '-File $controller @a' not in line:
                    self.assertIn('Quietly {', line, name)


class SimulatedRetentionTest(unittest.TestCase):
    """Simulate 90 days of daily chat files and hourly pruning; size and file count must level off (#268)."""

    def test_90_days_of_helper_files_levels_off(self):
        import time
        from tests.helpers import fresh_sb
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        proj = tmp / 'projects' / 'repo'
        proj.mkdir(parents=True)
        sb = fresh_sb(tmp)
        sb_home = sb.SB_HOME
        day_s = 86400
        base = 1770000000

        def touch(p, text, mtime):
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)
            os.utime(p, (mtime, mtime))

        def usage():
            files = [f for f in sb_home.rglob('*') if f.is_file()]
            return len(files), sum(f.stat().st_size for f in files)

        day65 = None
        with mock.patch.object(sb, 'projects_dirs', lambda: [tmp / 'projects']):
            for day in range(1, 91):
                now = base + day * day_s
                sid = f'{day:08x}-1111-2222-3333-444444444444'
                touch(proj / f'{sid}.jsonl', '{"type":"user"}\n', now)
                touch(sb_home / 'state' / f'{sid}.json', '{"ok":true}', now)
                touch(sb_home / 'state' / 'stopnotes' / f'{sid}.json', '{"kind":"working","text":"x","at":1}', now)
                touch(sb_home / 'handoffs' / f'{sid}.md', 'handoff ' * 20, now)
                touch(sb_home / 'handoffs' / f'thread-{sid}.md', 'thread ' * 20, now)
                touch(sb_home / 'seeds' / f'{day:012x}.md', 'seed ' * 10, now)
                touch(sb_home / 'pending' / f'{1000 + day}.json', '{"session_id":"test","held":"hi","ts":1}', now)
                touch(sb_home / 'queue' / f'j{day}.result.json', '{"ok":true,"finished":1}', now)
                touch(sb_home / 'tmp' / f'prompt-{day}.txt', 'prompt', now)
                uday = time.strftime('%Y-%m-%d', time.gmtime(now))
                touch(sb_home / 'uploads' / uday / f'img-{day}.png', 'x' * 512, now)
                sb._mark_upload(sb_home / 'uploads' / uday / f'img-{day}.png')
                os.utime(sb_home / 'uploads' / uday, (now, now))
                sb.prune_state(now, force=True)
                if day == 65:
                    day65 = usage()
            day90 = usage()

        self.assertIsNotNone(day65)
        # After the 60-day max retention window, day 90 must stay level with day 65 rather than growing with total days.
        self.assertLessEqual(day90[0], day65[0] + 5, f'file count kept growing: day65={day65}, day90={day90}')
        self.assertLessEqual(day90[1], int(day65[1] * 1.1) + 1024, f'disk size kept growing: day65={day65}, day90={day90}')


if __name__ == '__main__':
    unittest.main()
