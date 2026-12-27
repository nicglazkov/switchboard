"""agent.json: what the server's check-in says about this computer, and the folders and drives a person added here. Those
are typed in and kept nowhere else, so a file that can't be read for a moment is never written over."""
import contextlib, io, json, os, stat, sys, threading, unittest
from pathlib import Path
from unittest import mock
from tests.test_agent_safe import ZEROS, kept, read, shut
from tests.test_rpc import NOW, SID_A, RpcBase

MINE = {'machine': 'desk', 'servers': ['http://192.0.2.5:8130'], 'roam': False, 'options': {'ai_ask_cards': True},
        'places': [{'name': 'Data', 'path': '/mnt/data'}]}


@contextlib.contextmanager
def held_open(p):
    """Another program has p open and shares it with nobody, as an antivirus or a sync program does (Windows)."""
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL('kernel32', use_last_error=True)
    k.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    k.CreateFileW.restype, k.CloseHandle.argtypes = wintypes.HANDLE, [wintypes.HANDLE]
    h = k.CreateFileW(str(p), 0x80000000, 0, None, 3, 0, None)  # GENERIC_READ, no sharing, OPEN_EXISTING
    if h == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        yield
    finally:
        k.CloseHandle(h)


class AgentConfTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.p = self.sb.SB_HOME / 'agent.json'
        self.drive = (self.root / 'drive').resolve()
        self.drive.mkdir(parents=True)
        self.p.parent.mkdir(parents=True, exist_ok=True)
        self.p.write_text(json.dumps(MINE), encoding='utf-8')

        self.sb.CONF_WAIT = 0.1

    def poll(self, **kw):
        self.sb.remember_identity(dict({'verb': 'list', 'as': 'desk', 'servers': ['http://192.0.2.9:8130']}, **kw))

    def cli(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = self.sb.places_cli(list(args))
        return code, err.getvalue()

    def nothing_is_written(self, closed):
        """Every way to write it, while it can't be read."""
        was = self.p.read_bytes()
        with closed:
            self.poll()
            said = [self.cli('add', str(self.drive), '--name', 'New'), self.cli('remove', 'Data'), self.cli('roam', 'on')]
        for code, err in said:
            self.assertEqual(code, 1)
            self.assertIn('Nothing was changed', err)
            self.assertIn('agent.json', err)
        self.assertEqual(self.p.read_bytes(), was)
        self.assertEqual(kept(self.p), [], 'it is not damaged')
        self.poll()  # and the next check-in is as always
        self.assertEqual(read(self.p), dict(MINE, servers=['http://192.0.2.9:8130']))

    def test_a_file_that_is_busy_is_left_alone(self):
        self.nothing_is_written(shut(self.p))

    @unittest.skipIf(sys.platform == 'win32' or getattr(os, 'geteuid', lambda: 1)() == 0, 'needs a file its owner cannot read')
    def test_a_file_without_permission_is_left_alone(self):
        @contextlib.contextmanager
        def no_permission():
            self.p.chmod(0)
            try:
                yield
            finally:
                self.p.chmod(stat.S_IRUSR | stat.S_IWUSR)
        self.nothing_is_written(no_permission())

    @unittest.skipUnless(sys.platform == 'win32', 'Windows only')
    def test_a_file_another_program_holds_is_left_alone(self):
        self.nothing_is_written(held_open(self.p))

    def test_a_damaged_file_is_put_aside_first(self):
        for write in (self.poll, lambda: self.cli('add', str(self.drive), '--name', 'New')):
            for bad in (ZEROS, b'{"places": [{"name": "Data"', b'[1]'):
                for f in self.p.parent.glob('agent.json*'):
                    f.unlink()
                self.p.write_bytes(bad)
                write()
                self.assertEqual([(self.p.parent / n).read_bytes() for n in kept(self.p)], [bad])
                self.assertTrue(read(self.p))

    def test_a_damaged_file_goes_back_to_its_last_good_copy(self):
        self.poll()
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()  # a new process
        self.poll()  # says nothing new, and the file is put back all the same
        self.assertEqual(read(self.p)['places'], MINE['places'])

    def test_the_copy_is_never_a_write_behind(self):
        """What was removed, or turned off, does not come back after damage."""
        self.poll(roam=True)
        self.cli('remove', 'Data')
        self.poll(roam=False)
        self.assertEqual(read(self.p.with_name('agent.json.bak')), read(self.p))
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()
        self.poll(roam=False)
        self.assertEqual((read(self.p)['places'], read(self.p)['roam']), ([], False))
        self.assertNotIn('unread', read(self.p))

    def test_answering_antigravity_is_off_unless_the_server_says_so_each_time(self):
        self.assertFalse(self.sb.agy_gate_on())
        for odd in (False, 'yes', 1, None):
            self.poll(agy_answers=odd)
            self.assertFalse(self.sb.agy_gate_on(), odd)
            self.assertNotIn('agy_answers', read(self.p))
        self.poll(agy_answers=True)
        self.assertTrue(self.sb.agy_gate_on())
        self.assertFalse(self.sb.gate_on(), "Claude's stays the file")
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()
        self.assertFalse(self.sb.agy_gate_on(), 'nobody knows what was chosen')
        self.cli('add', str(self.drive), '--name', 'New')  # written anew from the copy, before a check-in
        self.assertFalse(self.sb.agy_gate_on())
        self.poll()  # another server, or it was turned off meanwhile
        self.assertFalse(self.sb.agy_gate_on())
        self.poll(agy_answers=True)
        self.poll()
        self.assertFalse(self.sb.agy_gate_on())

    def test_a_computer_set_up_before_gets_its_copy_at_a_check_in(self):
        """Nothing new is said, so nothing else would make one."""
        self.poll(servers=MINE['servers'])
        self.assertEqual(read(self.p), MINE)
        self.assertEqual(read(self.p.with_name('agent.json.bak')), MINE)

    def test_only_one_read_decides(self):
        """The file is read once and changed from that. A second read that failed made a good file count as damaged."""
        real, seen = Path.read_bytes, []

        def read_bytes(f):
            raw = real(f)
            if f == self.p:
                seen.append(1)
            return raw

        def read_text(f, *a, **kw):
            if f == self.p and seen:
                raise PermissionError(13, 'in use')
            return real(f).decode('utf-8')
        with mock.patch.object(Path, 'read_bytes', read_bytes), mock.patch.object(Path, 'read_text', read_text):
            self.cli('add', str(self.drive), '--name', 'More')
        self.assertTrue(seen)
        d = read(self.p)
        self.assertEqual([x['name'] for x in d['places']], ['Data', 'More'])
        self.assertEqual({k: d.get(k) for k in MINE if k != 'places'}, {k: v for k, v in MINE.items() if k != 'places'})
        self.assertNotIn('unread', d)

    def test_a_copy_that_fails_leaves_the_one_before(self):
        self.poll(roam=False)
        bak = self.p.with_name('agent.json.bak')
        was, real = read(bak), self.sb._to_disk

        def full(f):
            if isinstance(f.name, int):  # the copy: it is opened by number, for its mode
                raise OSError(28, 'No space left on device')
            return real(f)
        with mock.patch.object(self.sb, '_to_disk', full):
            self.cli('remove', 'Data')
        self.assertEqual(read(bak), was)
        self.assertEqual([n for n in os.listdir(self.p.parent) if n.endswith('.tmp')], [])
        self.poll(roam=False)
        self.assertEqual(read(bak), read(self.p), 'made at the next check-in')

    def test_an_empty_or_damaged_copy_is_made_again(self):
        self.poll(roam=False)
        bak = self.p.with_name('agent.json.bak')
        for raw in (b'', ZEROS, b'[]'):
            bak.write_bytes(raw)
            self.poll(roam=False)
            self.assertEqual(read(bak), read(self.p))

    def test_a_copy_that_is_busy_is_waited_for(self):
        """The file is damaged and its good copy won't open: nothing is written from "nothing"."""
        self.poll(roam=False)
        good, bak = read(self.p), self.p.with_name('agent.json.bak')
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()
        with shut(bak):
            self.poll(roam=False)
        self.assertEqual(self.p.read_bytes(), ZEROS)
        self.assertFalse(self.sb.roam_on())
        self.poll(roam=False)
        self.assertEqual(read(self.p), good)

    def test_uninstall_keeps_the_file_and_its_copies_together(self):
        """In a made-up home, with nothing of Switchboard's in it but these files."""
        self.poll(roam=False)
        bad, home = self.p.with_name('agent.json.bad-20260101-000000'), self.tmp / 'home'
        bad.write_bytes(ZEROS)
        home.mkdir()
        with mock.patch.object(self.sb, 'IS_WIN', False):  # no scheduled task is asked for
            self.sb.uninstall(home)
        self.assertTrue(self.p.exists() and bad.exists() and self.p.with_name('agent.json.bak').exists())

    def test_a_place_and_a_check_in_at_the_same_moment_both_stay(self):
        real, other = self.sb._jput, []

        def put(p, *a, **kw):  # the check-in comes between the command's read and its write
            if p == self.p and not other:
                other.append(threading.Thread(target=self.poll))
                other[0].start()
                other[0].join(0.3)  # it waits its turn, or has written already
            return real(p, *a, **kw)
        with mock.patch.object(self.sb, '_jput', put):
            self.assertEqual(self.cli('add', str(self.drive), '--name', 'New')[0], 0)
            other[0].join(30)
        got = read(self.p)
        self.assertEqual([x['name'] for x in got['places']], ['Data', 'New'])
        self.assertEqual(got['servers'], ['http://192.0.2.9:8130'])

    def test_a_check_in_with_nothing_new_writes_nothing(self):
        self.poll()
        with mock.patch.object(self.sb, 'held', side_effect=AssertionError('no need')):
            self.poll()

    def test_a_first_check_in_makes_the_file(self):
        self.p.unlink()
        self.poll()
        self.assertEqual(read(self.p), {'machine': 'desk', 'servers': ['http://192.0.2.9:8130']})

    def test_unconfigured_server_does_not_overwrite_saved_server_addresses(self):
        # First setup: a computer with no saved server addresses yet accepts them even when servers_unset is true.
        self.p.unlink()
        self.poll(servers=['http://192.0.2.9:8130'], servers_unset=True)
        self.assertEqual(read(self.p)['servers'], ['http://192.0.2.9:8130'])
        # Once saved, an unconfigured server (new/lost data folder) does not overwrite them.
        self.poll(servers=['http://192.0.2.55:8130'], servers_unset=True)
        self.assertEqual(read(self.p)['servers'], ['http://192.0.2.9:8130'])
        # Once configured (servers_unset absent/False), the computer takes the new server's addresses.
        self.poll(servers=['http://192.0.2.55:8130'])
        self.assertEqual(read(self.p)['servers'], ['http://192.0.2.55:8130'])

    def test_a_place_that_could_not_be_saved_says_so(self):
        with mock.patch.object(self.sb, '_jput', side_effect=OSError(28, 'No space left on device')):
            code, err = self.cli('remove', 'Data')
        self.assertEqual(code, 1)
        self.assertIn("couldn't be saved", err)


class LimitTest(RpcBase):
    """Roaming off is a limit someone set. A file that can't be read says nothing about it, so it is not lifted."""
    def setUp(self):
        super().setUp()
        os.environ.pop('SB_ROOT')  # the Claude folder comes from agent.json, as on a real computer
        self.home, self.drive = self.tmp / 'home', self.tmp / 'drive'
        self.claude, self.outside = self.home / 'Claude', self.home / 'Documents' / 'site'
        for d in (self.claude / 'proj', self.outside, self.drive):
            d.mkdir(parents=True)
        os.environ['SB_USER_HOME'] = str(self.home)
        self.addCleanup(os.environ.pop, 'SB_USER_HOME', None)
        self.sb.trigger_launcher = lambda: None
        self.sb.CONF_WAIT = 0.1
        self.p = self.sb.SB_HOME / 'agent.json'
        self.p.parent.mkdir(parents=True, exist_ok=True)
        self.p.write_text(json.dumps(dict(MINE, root=str(self.claude), places=[{'name': 'Data', 'path': str(self.drive)}])), encoding='utf-8')

    def rpc(self, **req):
        return self.sb.rpc(req, NOW, agents=[])

    def start(self, folder):
        return self.rpc(verb='start', folder=folder, prompt='hello', trust=True)

    def queued(self):
        return [json.loads(f.read_text(encoding='utf-8'))['cwd'] for f in self.sb.paths_q()['queue'].glob('*.json')]

    def known_limits_hold(self, closed):
        self.sb.agent_conf()  # this process has read it
        with closed:
            self.assertFalse(self.sb.roam_on())
            self.assertIn('keeps chats in its Claude folder', self.start('~/Documents/site')['error'])
            self.assertEqual(self.queued(), [])
            self.assertTrue(self.start('proj')['ok'], 'what was allowed still is')
            self.assertEqual(self.queued(), [str(self.claude / 'proj')])
            self.assertEqual(self.sb.resolve_folder('@Data'), self.drive)
            self.assertTrue(self.sb.option('ai_ask_cards'))

    def unknown_limits_are_strict(self, closed):
        """The first read of a new process."""
        self.transcript(SID_A, str(self.outside), NOW - 60)
        with closed:
            for folder in ('~/Documents/site', '~', 'Documents/site', 'proj', '', None, '@Data'):
                with self.subTest(folder=folder):
                    self.assertIn("aren't known right now", self.start(folder)['error'])
            for verb in ('resume', 'fresh'):
                self.assertIn("aren't known right now", self.rpc(verb=verb, sid=SID_A)['error'])
            self.assertEqual(self.queued(), [])
            with self.assertRaises(ValueError):
                self.sb.launch_dir(str(self.outside))  # a chat queued before
            self.assertFalse(self.sb.roam_on())
            self.assertEqual(self.sb.local_places(), [])
            self.assertFalse(self.sb.option('ai_ask_cards'))
            self.assertFalse(self.rpc(verb='places')['ok'])
            got = self.rpc(verb='list')
            self.assertTrue(got['ok'], 'the chats are still listed')
            self.assertEqual([(s['sid'], s['folder']) for s in got['sessions']], [(SID_A, None)])
            self.assertEqual((got['root'], got['root_set'], got['root_suggest']), (None, None, None))
        self.assertIn('keeps chats in its Claude folder', self.start('~/Documents/site')['error'])
        self.assertTrue(self.start('proj')['ok'])

    def test_busy_after_it_was_read(self):
        self.known_limits_hold(shut(self.p))

    def test_busy_at_the_first_read(self):
        self.unknown_limits_are_strict(shut(self.p))

    @unittest.skipUnless(sys.platform == 'win32', 'Windows only')
    def test_held_by_another_program_after_it_was_read(self):
        self.known_limits_hold(held_open(self.p))

    @unittest.skipUnless(sys.platform == 'win32', 'Windows only')
    def test_held_by_another_program_at_the_first_read(self):
        self.unknown_limits_are_strict(held_open(self.p))

    def test_a_damaged_file_is_strict_too(self):
        self.p.write_bytes(ZEROS)
        self.assertIn("aren't known right now", self.start('~/Documents/site')['error'])
        self.sb.places_cli(['remove', 'Nothing'])  # written anew by someone who did not speak of roaming
        self.assertIs(read(self.p)['roam'], False)
        for folder in ('~/Documents/site', 'Documents/site', ''):  # nor of the Claude folder
            self.assertIn("aren't known right now", self.start(folder)['error'])
        self.sb.remember_identity({'verb': 'list', 'root': str(self.claude), 'roam': False})
        self.assertTrue(self.start('proj')['ok'])
        self.assertEqual(self.sb.roam_on(), False)

    def test_a_file_put_aside_is_not_a_computer_without_one(self):
        """Damaged, and the disk is full: nothing new is there yet."""
        self.sb.remember_identity({'roam': False})
        good = read(self.p)
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()
        with mock.patch.object(self.sb, '_write_then_replace', side_effect=OSError(28, 'No space left on device')):
            self.sb.remember_identity({'roam': False})
        self.assertFalse(self.p.exists())
        self.assertFalse(self.sb.roam_on())
        for folder in ('~/Documents/site', 'Documents/site', ''):
            self.assertIn("aren't known right now", self.start(folder)['error'])
        self.sb.remember_identity({'roam': False})  # there is room again
        self.assertEqual(read(self.p), good, 'the places too')
        self.assertTrue(self.start('proj')['ok'])

    def test_nobody_sees_no_file_while_a_new_one_is_written(self):
        self.sb.remember_identity({'roam': False})
        self.p.write_bytes(ZEROS)
        self.sb._conf_last.clear()
        real, seen = self.sb._write_then_replace, []

        def write(p, *a, **kw):
            if p == self.p:
                self.sb._conf_last.clear()  # as another process sees it
                seen.append((self.sb.roam_on(), self.start('~/Documents/site')['ok']))
            return real(p, *a, **kw)
        with mock.patch.object(self.sb, '_write_then_replace', write):
            self.sb.remember_identity({'roam': False})
        self.assertEqual(seen, [(False, False)])

    def test_a_copy_lifts_no_limit(self):
        """However old it is: until the server says so again, roaming is off and nothing starts."""
        self.p.with_name('agent.json.bak').write_text(json.dumps(dict(MINE, roam=True, root=str(self.home))), encoding='utf-8')
        self.p.write_bytes(ZEROS)
        self.assertEqual(self.sb.places_cli(['add', str(self.drive), '--name', 'More']), 0)
        self.assertFalse(self.sb.roam_on())
        self.assertFalse(self.sb.option('ai_ask_cards'))
        self.assertIn('was damaged', self.start('~/Documents/site')['error'])
        self.sb.remember_identity({'roam': True, 'root': str(self.claude)})
        self.assertTrue(self.start('~/Documents/site')['ok'])
        self.assertEqual([x['name'] for x in self.sb.local_places()], ['Data', 'More'])

    def test_a_short_moment_is_waited_out(self):
        """An antivirus holds it for the first few reads of a new process."""
        self.sb.CONF_WAIT = 5
        real, left = Path.read_text, [3]

        def read_text(f, *a, **kw):
            if f == self.p and left[0]:
                left[0] -= 1
                raise PermissionError(13, 'in use')
            return real(f, *a, **kw)
        with mock.patch.object(Path, 'read_text', read_text):
            self.assertTrue(self.start('proj')['ok'])
        self.assertEqual(left, [0])

    def test_it_says_what_is_wrong_and_with_which_file(self):
        with shut(self.p), mock.patch.object(self.sb, 'IS_WIN', False):
            said = self.start('proj')['error']
        self.assertIn('no permission to read its settings file', said)
        self.assertIn('agent.json', said)
        self.assertNotIn('in a moment', said)
        with shut(self.p), mock.patch.object(self.sb, 'IS_WIN', True):  # there a busy file says the same as a forbidden one
            self.assertIn('Try again in a moment', self.sb.conf_problem())

    def test_a_folder_in_home_is_refused_too_where_the_claude_folder_is_known(self):
        with shut(self.p), mock.patch.dict(os.environ, SB_ROOT=str(self.claude)):
            for folder in ('~/Documents/site', '@Data'):
                with self.assertRaises(ValueError) as e:
                    self.sb.resolve_folder(folder)
                self.assertIn("aren't known right now", str(e.exception))
            self.assertEqual(self.sb.resolve_folder('proj'), self.claude / 'proj')

    def test_a_limit_this_process_wrote_is_known(self):
        self.sb.remember_identity({'roam': True})
        self.sb.remember_identity({'roam': False})
        with shut(self.p):
            self.assertFalse(self.sb.roam_on())

    def test_no_file_is_as_always(self):
        self.p.unlink()
        self.assertTrue(self.sb.roam_on())
        self.assertEqual(self.sb.resolve_folder('~/Documents/site'), self.outside)


if __name__ == '__main__':
    unittest.main()
