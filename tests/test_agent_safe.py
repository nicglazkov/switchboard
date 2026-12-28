"""The helper's files that are read, changed and written back: one that cannot be read is not taken for an empty one.

A power cut left a state file full of zeros. Read as "nothing", the next rename wrote one name over the whole list.
The damaged file is now kept as <name>.bad-<time>, and the copy from before its last write (<name>.bak) is used."""
import contextlib, io, json, os, stat, threading, unittest
from pathlib import Path
from unittest import mock
from tests.test_rpc import RpcBase, SID_A, SID_B

ZEROS = b'\x00' * 439
SID_C = 'cccccccc-1111-2222-3333-444444444444'


def kept(p):
    return sorted(n for n in os.listdir(p.parent) if n.startswith(p.name + '.bad-'))


def read(p):
    return json.loads(p.read_text(encoding='utf-8'))


@contextlib.contextmanager
def shut(*ps):
    """These files are there and will not open (no permission, held by another program). Everything else reads."""
    ps, rb, rt = [str(p) for p in ps], Path.read_bytes, Path.read_text

    def read_bytes(self):
        if str(self) in ps:
            raise PermissionError(13, 'in use')
        return rb(self)

    def read_text(self, *a, **kw):
        if str(self) in ps:
            raise PermissionError(13, 'in use')
        return rt(self, *a, **kw)
    with mock.patch.object(Path, 'read_bytes', read_bytes), mock.patch.object(Path, 'read_text', read_text):
        yield


class SafeReadTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.p = self.sb.paths()['state'] / 'x.json'

    def test_a_file_that_is_not_there_is_empty_and_leaves_nothing_behind(self):
        self.assertEqual(self.sb._jsafe(self.p), {})
        self.assertEqual(os.listdir(self.p.parent), [])

    def test_a_good_file_is_read_as_it_is(self):
        self.sb._jput(self.p, {'a': 1})
        self.assertEqual(self.sb._jsafe(self.p), {'a': 1})
        self.assertEqual(kept(self.p), [])

    def test_a_damaged_file_goes_back_to_the_copy_from_before_its_last_write(self):
        self.sb._jput(self.p, {'a': 1}, keep=True)
        self.sb._jput(self.p, {'a': 1, 'b': 2}, keep=True)
        self.assertEqual(read(self.p.with_name('x.json.bak')), {'a': 1})
        for bad in (ZEROS, b'', b'{"a": 1, "b"', b'[1, 2]', b'"text"', b'\xff\xfe'):
            self.p.write_bytes(bad)
            self.assertEqual(self.sb._jsafe(self.p), {'a': 1}, bad)
        self.assertLessEqual(len(kept(self.p)), self.sb.BAD_KEEP)
        self.assertIn('x.json could not be read', self.sb.paths()['log'].read_text(encoding='utf-8'))

    def test_with_no_copy_it_is_empty_and_the_damaged_file_is_kept(self):
        self.p.write_bytes(ZEROS)
        self.assertEqual(self.sb._jsafe(self.p), {})
        self.assertEqual(len(kept(self.p)), 1)
        self.assertEqual((self.p.parent / kept(self.p)[0]).read_bytes(), ZEROS)
        self.assertFalse(self.p.exists())

    def test_only_the_newest_damaged_copies_are_kept(self):
        for k in range(6):
            (self.p.parent / f'x.json.bad-20261101-00000{k}').write_bytes(b'old')
        self.p.write_bytes(ZEROS)
        self.sb._jsafe(self.p)
        self.assertEqual(len(kept(self.p)), self.sb.BAD_KEEP)
        self.assertNotIn('x.json.bad-20261101-000000', kept(self.p))

    def test_a_damaged_file_is_never_what_the_copy_is_made_from(self):
        self.sb._jput(self.p, {'a': 1}, keep=True)
        self.sb._jput(self.p, {'a': 2}, keep=True)
        self.p.write_bytes(ZEROS)
        self.sb._jput(self.p, {'a': 3}, keep=True)
        self.assertEqual(read(self.p.with_name('x.json.bak')), {'a': 1})

    def test_a_check_says_what_the_file_must_hold(self):
        self.sb._jput(self.p, {'tools': {'t': 1}}, keep=True)
        self.sb._jput(self.p, {'tools': {'t': 1, 'u': 2}}, keep=True)
        self.p.write_text('{"tools": 5}', encoding='utf-8')
        self.assertEqual(self.sb._jsafe(self.p, lambda d: isinstance(d.get('tools'), dict)), {'tools': {'t': 1}})

    def test_a_file_that_will_not_open_is_not_damage(self):
        self.sb._jput(self.p, {'a': 1}, keep=True)
        self.sb._jput(self.p, {'a': 1, 'b': 2}, keep=True)
        before = sorted(os.listdir(self.p.parent))
        with shut(self.p):
            self.assertEqual(self.sb._jsafe(self.p), {})
            with self.assertRaises(OSError):
                self.sb._jput(self.p, {'c': 3}, keep=True)  # what a caller made from that {} is not written over it
        with self.assertRaises(OSError):
            self.sb._jput(self.p, {'c': 3}, keep=True)  # nor a moment later, when it would open again
        self.assertEqual(sorted(os.listdir(self.p.parent)), before, 'nothing put aside, nothing left behind')
        self.assertEqual(read(self.p), {'a': 1, 'b': 2})
        self.assertEqual(self.sb._jsafe(self.p), {'a': 1, 'b': 2})
        self.sb._jput(self.p, {'a': 1, 'b': 2, 'c': 3}, keep=True)  # read again, so it may be written again
        self.assertEqual(read(self.p), {'a': 1, 'b': 2, 'c': 3})

    def test_a_dict_is_what_the_readers_get(self):
        for bad in (b'[1]', b'"x"', b'7', ZEROS):
            self.p.write_bytes(bad)
            self.assertEqual(self.sb._jdict(self.p), {}, bad)
        self.assertEqual(kept(self.p), [], 'a reader moves nothing')


class NamesTest(RpcBase):
    def names(self):
        return self.sb._names_files()[0]

    def name(self, sid, name):
        tp = self.cdir / 'projects' / 'p1' / f'{sid}.jsonl'
        if not tp.exists():
            self.transcript(sid, str(self.root / 'proj'), 1_800_000_000.0)
        return self.sb.set_given_name(sid, name, tp, running=True)

    def test_a_rename_after_the_list_was_damaged_keeps_the_other_names(self):
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        self.names().write_bytes(ZEROS)
        self.name(SID_C, 'third')
        got = read(self.names())
        self.assertEqual((got.get(SID_A), got.get(SID_C)), ('first', 'third'))
        self.assertEqual(len(kept(self.names())), 1)

    def test_the_names_waiting_for_their_chat_to_stop_are_kept_too(self):
        pp = self.sb._names_files()[1]
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        pp.write_bytes(ZEROS)
        self.sb.carry_name(SID_A, SID_C)
        self.assertEqual(read(pp).get(SID_A), 'first')

    def test_forgetting_one_name_does_not_forget_the_rest(self):
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        self.name(SID_C, 'third')
        self.names().write_bytes(ZEROS)
        self.sb.drop_given_name(SID_C)
        self.assertEqual(read(self.names()), {SID_A: 'first', SID_B: 'second'})

    def test_a_rename_while_the_list_will_not_open_fails_and_loses_nothing(self):
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        np, pp, wp = self.sb._names_files()
        for one in (np, pp, wp):
            before = {p: p.read_bytes() for p in (np, pp, wp)}
            with shut(one), self.assertRaises(OSError):
                self.name(SID_C, 'third')
            self.assertEqual({p: p.read_bytes() for p in (np, pp, wp)}, before, one.name)
            self.assertEqual(kept(one), [])
        self.assertIs(self.name(SID_C, 'third'), False)
        self.assertEqual(read(np), {SID_A: 'first', SID_B: 'second', SID_C: 'third'})

    def test_housekeeping_while_the_list_will_not_open_changes_nothing(self):
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        np, pp, wp = self.sb._names_files()
        before = {p: p.read_bytes() for p in (np, pp, wp)}
        with shut(np):
            self.sb.drop_given_name(SID_B)
        with shut(pp):
            self.sb.carry_name(SID_A, SID_C)
            self.sb.flush_names([])
        self.assertEqual({p: p.read_bytes() for p in (np, pp, wp)}, before)
        self.assertEqual(kept(np) + kept(pp), [])

    def test_a_damaged_list_waits_for_a_copy_that_will_not_open(self):
        self.name(SID_A, 'first')
        self.name(SID_B, 'second')
        np = self.names()
        for there in (True, False):  # damaged, or gone
            np.write_bytes(ZEROS) if there else np.unlink()
            with shut(np.with_name('names.json.bak')):
                with self.assertRaises(OSError):
                    self.name(SID_C, 'third')
                self.sb.drop_given_name(SID_A)
                self.sb.carry_name(SID_A, SID_C)
            self.assertEqual((np.exists(), kept(np), read(np.with_name('names.json.bak'))), (there, [], {SID_A: 'first'}))
        np.write_bytes(ZEROS)
        self.name(SID_C, 'third')
        self.assertEqual(read(np), {SID_A: 'first', SID_C: 'third'})

    def test_a_list_of_the_wrong_kind_does_not_stop_a_rename(self):
        self.names().write_text('[]', encoding='utf-8')
        self.assertIs(self.name(SID_A, 'first'), False)
        self.assertEqual(read(self.names()), {SID_A: 'first'})
        self.assertIsNone(self.sb.given_name(SID_B))


class MarksTest(RpcBase):
    def test_a_changed_file_keeps_what_it_held_before_the_damage(self):
        p = self.sb.paths()['state'] / 'dismissed.json'
        self.sb.locked_update(p, lambda d: dict(d, a=1))
        self.sb.locked_update(p, lambda d: dict(d, b=2))
        p.write_bytes(ZEROS)
        self.assertEqual(self.sb.locked_update(p, lambda d: dict(d, c=3)), {'a': 1, 'c': 3})
        self.assertEqual(len(kept(p)), 1)

    def test_a_file_that_will_not_open_is_left_alone(self):
        p = self.sb.paths()['state'] / 'dismissed.json'
        self.sb.locked_update(p, lambda d: dict(d, a=1))
        asked = []
        with shut(p):
            self.assertIsNone(self.sb.locked_update(p, lambda d: asked.append(d) or dict(d, b=2)))
        self.assertEqual((asked, read(p), kept(p)), ([], {'a': 1}, []))
        self.assertEqual(self.sb.locked_update(p, lambda d: dict(d, c=3)), {'a': 1, 'c': 3})

    def test_must_update_raises_and_user_changes_never_pass_for_done(self):
        p = self.sb.paths()['state'] / 'dismissed.json'
        self.sb.locked_update(p, lambda d: dict(d, a=1))
        with shut(p):
            with self.assertRaises(OSError):
                self.sb.locked_update(p, lambda d: dict(d, b=2), must=True, retry=0.05)
        # accounts_update gives plain RpcError instead of KeyError when accounts.json can't be opened
        af = self.sb.accounts_file()
        self.sb._jput(af, {'v': 1, 'accounts': []})
        with shut(af):
            with self.assertRaisesRegex(self.sb.RpcError, 'could not be saved'):
                self.sb.accounts_update(lambda rows: rows)
        # _handover_info raises OSError when info.json can't be opened
        hid = 'a1b2c3d4e5f6'
        hp = self.sb.SB_HOME / 'handovers' / hid / 'info.json'
        hp.parent.mkdir(parents=True, exist_ok=True)
        self.sb._jput(hp, {'from': SID_A, 'agent': 'claude'})
        with shut(hp):
            with self.assertRaises(OSError):
                self.sb._handover_info(hid, began=100.0)
        # dismiss fails with an error instead of ok when dismissed.json can't be opened
        self.transcript(SID_A, str(self.root), 100.0)
        with shut(p):
            r = self.sb.rpc({'verb': 'dismiss', 'sid': SID_A}, 100.0, [])
        self.assertFalse(r.get('ok'))
        self.assertIn('could not be dismissed', r.get('error', ''))
        # codex rename fails with RpcError instead of ok when run file can't be opened
        run = '1' * 20
        rp = self.sb._codex_run_path(run)
        rp.parent.mkdir(parents=True, exist_ok=True)
        self.sb._jput(rp, {'run': run, 'sid': SID_A, 'account': 'codex-default', 'cwd': str(self.root)})
        with shut(rp), mock.patch.object(self.sb, 'codex_runs', return_value=[{'run': run, 'sid': SID_A}]):
            with self.assertRaisesRegex(self.sb.RpcError, 'could not be saved'):
                self.sb.rpc_codex('rename', {'sid': SID_A, 'name': 'New'}, 100.0, {'run': run, 'sid': SID_A}, alive=set())
        with shut(rp), self.assertRaises(self.sb.RpcError):
            self.sb.rpc_codex('rename', {'sid': SID_A, 'name': 'Work'}, 100.0, {'run': run, 'sid': SID_A}, alive=set())
        # codex_stop_run refuses to kill tmux if process list ('left') couldn't be saved
        with shut(rp), mock.patch.object(self.sb, 'IS_WIN', False), \
                mock.patch.object(self.sb, '_codex_ps', return_value=[]), \
                mock.patch.object(self.sb, '_codex_under', return_value=[(99999, 1.0)]):
            self.assertFalse(self.sb.codex_stop_run(run))


class LibraryIndexTest(RpcBase):
    def test_a_damaged_index_does_not_forget_the_installed_tools(self):
        p = self.sb.lib_root() / 'index.json'
        for t in ('one', 'two'):
            self.sb._lib_change(lambda tools: tools.update({t: {'version': '1'}}))
        p.write_bytes(ZEROS)
        self.assertEqual(self.sb.lib_index(), {'tools': {'one': {'version': '1'}}})
        self.assertEqual(len(kept(p)), 1)
        p.write_text('{"tools": []}', encoding='utf-8')
        self.assertEqual(self.sb.lib_index(), {'tools': {'one': {'version': '1'}}})
        p.write_text('{"tools": []}', encoding='utf-8')
        self.sb._lib_change(lambda tools: tools.update({'three': {'version': '1'}}))  # an install right after the damage
        self.assertEqual(sorted(read(p)['tools']), ['one', 'three'])

    def test_an_index_that_will_not_open_is_not_written_over(self):
        p = self.sb.lib_root() / 'index.json'
        full = {'tools': {'one': {'version': '1'}, 'two': {'version': '1'}}}
        add = lambda tools: tools.update({'three': {'version': '1'}})
        self.sb._lib_change(lambda tools: tools.update(full['tools']))
        with shut(p):
            self.assertEqual(self.sb.lib_index(), {'tools': {}})
            with self.assertRaisesRegex(ValueError, "can't be read"):
                self.sb._lib_change(add)  # an install made from "no tools"
        self.assertEqual((read(p), kept(p)), (full, []))
        self.assertEqual(self.sb.lib_index(), full)
        self.sb._lib_change(add)
        self.assertEqual(sorted(read(p)['tools']), ['one', 'three', 'two'])

    def test_a_damaged_index_waits_for_a_copy_that_will_not_open(self):
        p, add = self.sb.lib_root() / 'index.json', lambda tools: tools.update({'three': {'version': '1'}})
        for t in ('one', 'two'):
            self.sb._lib_change(lambda tools: tools.update({t: {'version': '1'}}))
        p.write_bytes(ZEROS)
        with shut(p.with_name('index.json.bak')):
            self.assertEqual(self.sb.lib_index(), {'tools': {}})
            with self.assertRaisesRegex(ValueError, "can't be read"):
                self.sb._lib_change(add)
        self.assertEqual((p.read_bytes(), kept(p)), (ZEROS, []))
        for _ in range(2):  # the first look puts the damaged file aside, and the next one still finds the tools
            self.assertEqual(self.sb.lib_index(), {'tools': {'one': {'version': '1'}}})
        self.sb._lib_change(add)
        self.assertEqual(sorted(read(p)['tools']), ['one', 'three'])

    def test_no_index_is_no_tools(self):
        self.assertEqual(self.sb.lib_index(), {'tools': {}})
        self.assertFalse((self.sb.lib_root() / 'index.json.bak').exists())


@unittest.skipIf(os.name == 'nt', 'file modes')
class SecretsFileTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.s = self.sb.FileSecrets(self.tmp / 'home' / 'secrets.json')

    def test_a_damaged_file_does_not_cost_the_other_secrets(self):
        self.s.set('tool', 'A_KEY', 'one')
        self.s.set('tool', 'B_KEY', 'two')
        self.s.path.write_bytes(ZEROS)
        self.s.set('tool', 'C_KEY', 'three')
        self.assertEqual((self.s.get('tool', 'A_KEY'), self.s.get('tool', 'C_KEY')), ('one', 'three'))
        for n in os.listdir(self.s.path.parent):
            self.assertEqual(stat.S_IMODE(os.stat(self.s.path.parent / n).st_mode), 0o600, n)

    def test_removing_one_after_damage_keeps_the_rest(self):
        self.s.set('tool', 'A_KEY', 'one')
        self.s.set('tool', 'B_KEY', 'two')
        self.s.set('tool', 'C_KEY', 'three')
        self.s.path.write_bytes(ZEROS)
        self.assertTrue(self.s.rm('tool', 'B_KEY'))
        self.assertEqual((self.s.get('tool', 'A_KEY'), self.s.get('tool', 'B_KEY')), ('one', None))

    def test_a_removed_secret_is_not_left_in_the_copy(self):
        self.s.set('tool', 'A_KEY', 'one')
        self.s.set('tool', 'B_KEY', 'hunter-two')
        self.assertTrue(self.s.rm('tool', 'B_KEY'))
        bak = self.s.path.with_name('secrets.json.bak')
        self.assertNotIn('hunter-two', bak.read_text(encoding='utf-8'))
        self.assertEqual(stat.S_IMODE(os.stat(bak).st_mode), 0o600)
        self.s.path.write_bytes(ZEROS)
        self.s.set('tool', 'C_KEY', 'three')
        self.assertEqual((self.s.get('tool', 'A_KEY'), self.s.get('tool', 'B_KEY')), ('one', None))

    def test_a_replaced_secret_is_not_left_in_the_copy(self):
        self.s.set('tool', 'A_KEY', 'leaked-one')
        self.s.set('tool', 'A_KEY', 'new-one')
        self.assertNotIn('leaked-one', self.s.path.with_name('secrets.json.bak').read_text(encoding='utf-8'))

    def full(self, copies=True):
        """A full disk, for the copy only or for every write."""
        real = self.sb._to_disk

        def to_disk(f):
            if copies and not isinstance(f.name, int):
                return real(f)
            raise OSError(28, 'No space left on device')
        return mock.patch.object(self.sb, '_to_disk', to_disk)

    def names(self):
        return sorted(n for n in os.listdir(self.s.path.parent) if 'secrets' in n and '.bad-' not in n and not n.endswith('.lock'))

    def holds(self, text):
        """The files here that hold this text."""
        d = self.s.path.parent
        return [n for n in self.names() if (d / n).is_file() and text.encode() in (d / n).read_bytes()]

    def two(self):
        self.s.set('tool', 'A_KEY', 'one')
        self.s.set('tool', 'B_KEY', 'hunter-two')

    def test_a_removed_or_replaced_secret_is_gone_when_no_copy_can_be_made(self):
        for change in (lambda: self.s.rm('tool', 'B_KEY'), lambda: self.s.set('tool', 'B_KEY', 'other')):
            self.two()
            with self.no_copy():
                change()
            self.assertEqual(self.holds('hunter-two'), [])
            self.assertEqual(self.names(), ['secrets.json'])
            self.s.path.write_bytes(ZEROS)
            self.s.set('tool', 'C_KEY', 'three')
            self.assertNotEqual(self.s.get('tool', 'B_KEY'), 'hunter-two')

    def no_copy(self):
        """A disk that is full after the new file, so there is no room for its copy (the second file written)."""
        real, n = self.sb._to_disk, []

        def to_disk(f):
            n.append(1)
            if len(n) % 2 == 0:
                raise OSError(28, 'No space left on device')
            return real(f)
        return mock.patch.object(self.sb, '_to_disk', to_disk)

    def test_a_missing_file_goes_back_to_its_copy(self):
        for change in (lambda: self.s.set('tool', 'C_KEY', 'three'), lambda: self.s.rm('tool', 'C_KEY')):
            self.two()
            self.s.path.unlink()
            self.assertEqual(self.s.get('tool', 'A_KEY'), 'one')
            change()
            self.assertEqual((self.s.get('tool', 'A_KEY'), self.s.get('tool', 'B_KEY')), ('one', 'hunter-two'))

    def test_a_key_that_cannot_be_read_is_not_called_missing(self):
        self.two()
        bak, out, err = self.s.path.with_name('secrets.json.bak'), io.StringIO(), io.StringIO()
        with shut(self.s.path):
            self.assertEqual(self.s.get('tool', 'A_KEY'), 'one', 'its copy has it')
        with shut(self.s.path, bak), mock.patch.object(self.sb, 'tool_declares', return_value=['A_KEY']):
            with self.assertRaisesRegex(OSError, "can't be opened right now"):
                self.s.get('tool', 'A_KEY')
            self.assertEqual(self.sb.secret_cli(['list', 'tool'], keys=self.s, out=out), 0)
            self.assertEqual(self.sb.secret_cli(['rm', 'tool', 'A_KEY'], keys=self.s, out=out), 1)
            self.assertEqual(self.sb.tool_run(['tool', '--', 'x'], env={}, keys=self.s, err=err), 1)
        self.assertIn("A_KEY can't be read right now", out.getvalue())
        self.assertIn("Not removed: The secrets file on this computer can't be opened right now.", out.getvalue())
        self.assertIn("didn't start. The secrets file", err.getvalue())
        self.assertEqual(self.s.get('tool', 'A_KEY'), 'one')

    def test_the_last_whole_copy_outlives_a_save_that_fails(self):
        real = self.sb._swap

        def swap(tmp, p):
            if p == self.s.path:
                raise PermissionError(13, 'in use')
            return real(tmp, p)
        for copies in (contextlib.nullcontext, self.no_copy):
            with self.subTest(copies=copies):
                self.two()
                self.s.path.write_bytes(ZEROS)
                with copies(), mock.patch.object(self.sb, '_swap', swap), self.assertRaises(OSError):
                    self.s.rm('tool', 'B_KEY')
                self.assertFalse(self.s.path.exists())
                self.assertEqual(self.s.get('tool', 'A_KEY'), 'one')

    def test_a_refused_removal_is_not_read_from_the_copy(self):
        real, bak = self.sb._swap, self.s.path.with_name('secrets.json.bak')
        for copy, once in ((True, False), (False, False), (True, True)):
            with self.subTest(copy=copy, once=once), contextlib.ExitStack() as busy:
                self.two()
                if not copy:
                    bak.unlink()
                seen, out = [], io.StringIO()

                def swap(tmp, p):
                    if p == self.s.path:
                        busy.enter_context(shut(p))  # neither replaced nor read from here on
                        raise PermissionError(13, 'in use')
                    seen.append(p)
                    if once and len(seen) > 1:
                        raise PermissionError(13, 'in use')
                    return real(tmp, p)
                with mock.patch.object(self.sb, '_swap', swap):
                    self.assertEqual(self.sb.secret_cli(['rm', 'tool', 'B_KEY'], keys=self.s, out=out), 1)
                if once:
                    self.assertIn("It isn't sure whether B_KEY for tool is removed.", out.getvalue())
                    self.assertNotIn('Not removed', out.getvalue())
                elif copy:
                    self.assertIn('Not removed', out.getvalue())
                    self.assertEqual(self.s.get('tool', 'B_KEY'), 'hunter-two')
                else:
                    self.assertFalse(bak.exists())
                    with self.assertRaisesRegex(OSError, "can't be opened right now"):
                        self.s.get('tool', 'B_KEY')

    def test_a_full_disk_changes_nothing_and_leaves_no_temp_file(self):
        self.two()
        with self.full(copies=False), self.assertRaises(OSError):
            self.s.rm('tool', 'B_KEY')
        self.assertEqual((self.names(), self.s.get('tool', 'B_KEY')), (['secrets.json', 'secrets.json.bak'], 'hunter-two'))

    def test_a_copy_that_cannot_be_deleted_is_told(self):
        self.two()
        real, out = Path.unlink, io.StringIO()

        def unlink(f, *a, **kw):
            if f.name == 'secrets.json.bak':
                raise PermissionError(13, 'in use')
            return real(f, *a, **kw)
        with mock.patch.object(Path, 'unlink', unlink), self.no_copy():
            self.assertEqual(self.sb.secret_cli(['rm', 'tool', 'B_KEY'], keys=self.s, out=out), 1)
        self.assertIn('B_KEY for tool is removed, but not everywhere', out.getvalue())
        self.assertIn('secrets.json.bak', out.getvalue())
        self.assertNotIn('hunter-two', out.getvalue())
        self.assertIsNone(self.s.get('tool', 'B_KEY'))
        self.assertFalse(self.s.rm('tool', 'B_KEY'), 'it was gone, and now its copy is too')
        self.assertEqual(self.holds('hunter-two'), [])

    def test_a_damaged_older_file_is_named_and_kept(self):
        self.two()
        self.s.path.write_bytes(b'{"tool/B_KEY": "hunter-two", ')
        os.chmod(self.s.path, 0o644)
        out = io.StringIO()
        self.assertEqual(self.sb.secret_cli(['rm', 'tool', 'B_KEY'], keys=self.s, out=out), 0)
        bad, = kept(self.s.path)
        self.assertIn('Removed B_KEY for tool.', out.getvalue())
        self.assertIn('A damaged older secrets file may still hold it: ', out.getvalue())
        self.assertIn(bad, out.getvalue())
        self.assertEqual(stat.S_IMODE(os.stat(self.s.path.with_name(bad)).st_mode), 0o600)

    # `secret rm tool B`, for every state of secrets.json and its copy, and for everything that can go wrong. Each cell:
    # the keys that are there right after. No B: the removed one is in no file any more. *: it is still in the old
    # copy, and gone after the next start. An old copy also holds O, a key that was removed long ago; with a good main
    # file it never comes back. x: nothing was there. busy: whole, but it won't open until the call is over. That is
    # refused, and nothing changes, unless the main file is good.
    # Killed: before the first rename, with the copy in place, with the main file in place. No room: only one new file
    # fits; then also killed before the old copy is deleted. A busy copy could not be put back, so there the main file
    # goes first.
    TABLE = """
    main    copy    | done | kill-before kill-copy-in kill-main-in | copy-fails main-fails | no-room no-room-kill
    good    good    | A    | AB          AB           A            | A          AB         | A       A*
    good    missing | A    | AB          AB           A            | A          AB         | A       A
    good    old     | A    | AB          AB           A            | A          AB         | A       A*
    damaged good    | A    | AB          A            A            | A          AB         | A       A*
    damaged missing | x    | x           x            x            | x          x          | x       x
    damaged old     | AO   | ABO         AO           AO           | AO         ABO        | AO      AO*
    missing good    | A    | AB          A            A            | A          AB         | A       A*
    missing missing | x    | x           x            x            | x          x          | x       x
    missing old     | AO   | ABO         AO           AO           | AO         ABO        | AO      AO*
    busy    good    | AB   | AB          AB           AB           | AB         AB         | AB      AB
    busy    missing | AB   | AB          AB           AB           | AB         AB         | AB      AB
    busy    old     | AB   | AB          AB           AB           | AB         AB         | AB      AB
    good    busy    | A    | AB          A            A*           | A          AB         | A       A*
    damaged busy    | AB   | AB          AB           AB           | AB         AB         | AB      AB
    missing busy    | AB   | AB          AB           AB           | AB         AB         | AB      AB
    busy    busy    | AB   | AB          AB           AB           | AB         AB         | AB      AB
    """

    def test_table_of_everything_that_can_go_wrong(self):
        rows = [line.replace('|', ' ').split() for line in self.TABLE.strip().splitlines()]
        for main, copy, *cells in rows[1:]:
            self.assertEqual(len(cells), 8)
            for event, want in zip(rows[0][2:], cells):
                with self.subTest(main=main, copy=copy, event=event):
                    self.assertEqual(self.one(main, copy, event), want)

    def test_the_same_table_for_a_new_value(self):
        """`secret set` over B. b: B with the new value. It is there wherever a removal took B out, and B still has the
        old value wherever that left B alone. With nothing there before, it is there from the first rename on."""
        rows = [line.replace('|', ' ').split() for line in self.TABLE.strip().splitlines()]
        for main, copy, *cells in rows[1:]:
            for event, gone in zip(rows[0][2:], cells):
                want = gone if 'B' in gone else gone.replace('A', 'Ab') if gone != 'x' else 'x' if event in ('kill-before', 'main-fails') else 'b'
                with self.subTest(main=main, copy=copy, event=event):
                    self.assertEqual(self.one(main, copy, event, lambda: self.s.set('tool', 'B', 'other')), want)

    def one(self, main, copy, event, change=None):
        class Killed(BaseException):
            pass
        d, sb, path = self.s.path.parent, self.sb, self.s.path
        d.mkdir(parents=True, exist_ok=True)
        for f in list(d.iterdir()):
            if 'secrets' in f.name and f.is_file():
                f.unlink()
        old = {sb.key_account('tool', k): f'key-{k.lower()}' for k in 'ABO'}
        now = {k: v for k, v in old.items() if v != 'key-o'}
        for f, how in ((path, main), (path.with_name('secrets.json.bak'), copy)):
            if how != 'missing':
                f.write_bytes(ZEROS if how == 'damaged' else json.dumps(old if how == 'old' else now).encode())
                f.chmod(0o600)
        replace, unlink, killed = os.replace, Path.unlink, []

        def kill():
            killed.append(1)
            raise Killed

        def renames(a, b):
            to = {'secrets.json.bak': 'copy', 'secrets.json': 'main'}.get(Path(b).name)
            if event == f'{to}-fails':
                raise PermissionError(13, 'in use')
            if to and event == 'kill-before':
                kill()
            replace(a, b)
            if to and event == f'kill-{to}-in':
                kill()

        def unlinks(f, *a, **kw):
            if event == 'no-room-kill' and f.name == 'secrets.json.bak':
                kill()
            if not killed:  # nothing is cleared up after a kill
                unlink(f, *a, **kw)
        room = self.no_copy() if event.startswith('no-room') else contextlib.nullcontext()
        busy = shut(*(f for f, how in ((path, main), (path.with_name('secrets.json.bak'), copy)) if how == 'busy'))
        with room, busy, mock.patch.object(os, 'replace', renames), mock.patch.object(Path, 'unlink', unlinks), \
                mock.patch.object(sb.os, 'getpid', return_value=2 ** 22 + 7):
            try:
                change() if change else self.s.rm('tool', 'B')
            except (Killed, OSError):
                pass

        def keys():
            got = {k: self.s.get('tool', k) for k in 'ABO'}
            self.assertLessEqual({(k, v) for k, v in got.items() if v}, {('A', 'key-a'), ('B', 'key-b'), ('B', 'other'), ('O', 'key-o')})
            return ''.join('b' if v == 'other' else k for k, v in got.items() if v) or 'x'
        after, left = keys(), 'B' not in keys() and self.holds('key-b')
        for f in self.names():
            self.assertEqual(stat.S_IMODE(os.stat(d / f).st_mode), 0o600, f)
        with mock.patch.object(sb, 'SB_HOME', d):
            sb.sweep_tmp()
        self.assertEqual(keys(), after, 'a start changes no key')
        if after != 'x':  # with nothing whole, a temp file may be all there is: it stays until something is
            self.assertEqual([f for f in self.names() if f.endswith('.tmp')], [])
        if 'B' not in after:
            self.assertEqual(self.holds('key-b'), [])
        self.s.set('tool', 'C', 'key-c')
        self.assertEqual(keys(), after)
        return after + ('*' if left else '')

    def test_a_temp_file_stays_while_nothing_else_is_whole(self):
        f = self.s.path.with_name(f'.secrets.{2 ** 22 + 7}.1.tmp')
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text('{}', encoding='utf-8')
        os.utime(f, (1, 1))
        self.s.path.write_bytes(ZEROS)
        with mock.patch.object(self.sb, 'SB_HOME', f.parent):
            self.sb.sweep_tmp()
            self.assertTrue(f.exists())
            self.s.path.write_text('{}', encoding='utf-8')
            self.sb.sweep_tmp()
        self.assertFalse(f.exists())

    def test_the_copy_is_a_file_of_its_own(self):
        self.s.set('tool', 'A_KEY', 'one')
        bak = self.s.path.with_name('secrets.json.bak')
        self.assertFalse(os.path.samefile(bak, self.s.path), 'not a link: damage to one must not reach the other')

    def test_a_file_that_will_not_open_is_not_written_over(self):
        self.s.set('tool', 'A_KEY', 'one')
        before = sorted(os.listdir(self.s.path.parent))
        with shut(self.s.path):
            with self.assertRaises(OSError):
                self.s.set('tool', 'B_KEY', 'two')
            with self.assertRaises(OSError):
                self.s.rm('tool', 'A_KEY')
        self.assertEqual(sorted(os.listdir(self.s.path.parent)), before)
        self.assertEqual(self.s.get('tool', 'A_KEY'), 'one')
        self.s.set('tool', 'B_KEY', 'two')
        self.assertEqual((self.s.get('tool', 'A_KEY'), self.s.get('tool', 'B_KEY')), ('one', 'two'))

    def test_two_saves_at_once_both_land(self):
        go, errs = threading.Barrier(8), []

        def one(k):
            try:
                go.wait()
                self.s.set('tool', f'KEY_{k}', f'v{k}')
            except Exception as e:  # noqa: BLE001
                errs.append(e)
        ts = [threading.Thread(target=one, args=(k,)) for k in range(8)]
        for t in ts:
            t.start()
        for t in ts:
            t.join()
        self.assertEqual(errs, [])
        self.assertEqual([self.s.get('tool', f'KEY_{k}') for k in range(8)], [f'v{k}' for k in range(8)])
        self.assertEqual([n for n in os.listdir(self.s.path.parent) if n.endswith('.tmp')], [])


class WrongKindTest(RpcBase):
    def test_state_files_that_hold_a_list_do_not_break_the_list_of_chats(self):
        st = self.sb.paths()['state']
        for n in ('index.json', 'dismissed.json', 'replaced.json', 'names.json', 'names_pending.json', 'flags.json',
                  'condensed.json', self.sb.TTL_FILE):
            (st / n).write_text('[1, 2]', encoding='utf-8')
        self.assertEqual(self.sb.launch_flags([], 1_800_000_000.0), {})
        self.transcript(SID_A, str(self.root / 'proj'), 1_800_000_000.0)
        r = self.sb.rpc({'verb': 'list'}, 1_800_000_000.0, agents=[])
        self.assertEqual((r['ok'], len(r['sessions'])), (True, 1))


if __name__ == '__main__':
    unittest.main()
