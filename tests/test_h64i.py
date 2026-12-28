"""Library receipts, local storage and account refresh on a slow computer."""
import contextlib
import io
from unittest import mock

from tests.test_rpc import NOW, RpcBase, SID_A


class HelperLibraryTest(RpcBase):
    def test_unreadable_chat_record_prevents_removing_its_tool(self):
        sb = self.sb
        folder = sb.lib_root() / 'demo' / '1'
        folder.mkdir(parents=True)
        sb._jput(sb.lib_root() / 'index.json', {'tools': {'demo': {'current': 1}}})
        sb.chat_tools_put(SID_A, ['demo'], {'demo': 1})
        receipt = sb.paths()['state'] / f'{SID_A}.tools'
        receipt.write_text('{', encoding='utf-8')
        with self.assertRaises(OSError):
            sb.library_drop({'tool': 'demo'}, lambda: [{'sessionId': SID_A, 'status': 'busy'}])
        self.assertEqual(sb.tool_dir('demo'), folder)

    def test_pending_receipt_read_failure_keeps_old_version(self):
        sb = self.sb
        folder = sb.lib_root() / 'demo' / '1'
        folder.mkdir(parents=True)
        sb._jput(sb.lib_root() / 'index.json', {'tools': {'demo': {'current': 2}}})
        p = sb.tools_pending_put(self.tmp, {'versions': {'demo': 1}}, sb.time.time())
        p.write_text('{', encoding='utf-8')
        with self.assertRaises(OSError):
            sb._prune_tool('demo', {1}, set())
        self.assertTrue(folder.is_dir())

    def test_chat_without_status_can_still_use_a_version(self):
        sb = self.sb
        chat = [{'sessionId': SID_A}]
        self.assertEqual(sb.tools_in_use('demo', chat), set())
        sb.chat_tools_put(SID_A, ['demo', 'missing'], {'demo': 1})
        self.assertEqual(sb.tools_in_use('demo', chat), {1})
        self.assertEqual(sb.tools_in_use('missing', chat), set())
        sb.chat_tools_put(SID_A, ['demo'], {'demo': 'unknown'})
        with self.assertRaises(OSError):
            sb.tools_in_use('demo', chat)
        self.assertEqual(sb.tools_in_use('other', chat), set())

    def test_incomplete_launch_delays_cleanup_only_until_expiry(self):
        sb = self.sb
        p = sb.tools_pending_put(self.tmp, {}, sb.time.time())
        with self.assertRaises(OSError):
            sb._tools_starting('demo')
        with mock.patch.object(sb.time, 'time', return_value=p.stat().st_mtime + sb.TOOLS_PENDING_FOR + 5):
            self.assertEqual(sb._tools_starting('demo'), set())

    def test_state_reads_one_index_even_with_many_tools(self):
        sb = self.sb
        rows = {'first': {'current': 1}, 'second': {'current': 1}}
        for name in rows:
            (sb.lib_root() / name / '1').mkdir(parents=True)
        with mock.patch.object(sb, 'lib_index', return_value={'tools': rows}) as index:
            state = sb.library_state(keys=mock.Mock(kind='fake', warning=None))
        self.assertEqual(set(state['tools']), set(rows))
        index.assert_called_once_with()

    def test_busy_file_prevents_all_three_writers(self):
        sb = self.sb
        store = sb.FileSecrets(self.tmp / 'storage.json')
        store.set('demo', 'TEST', 'first')
        backup = store._bak()
        backup.unlink()
        def busy(_):
            return contextlib.nullcontext(mock.Mock(got=False))
        with mock.patch.object(sb, 'held', busy):
            store.mend()
            self.assertFalse(backup.exists())
            with self.assertRaises(OSError):
                store.set('demo', 'TEST', 'second')
            with self.assertRaises(OSError):
                store.rm('demo', 'TEST')
        self.assertEqual(store.get('demo', 'TEST'), 'first')

    def test_list_survives_keychain_timeout(self):
        keys = mock.Mock(warning=None)
        keys.has.side_effect = ValueError('timeout')
        out = io.StringIO()
        with mock.patch.object(self.sb, 'tool_declares', return_value=['TEST']):
            self.sb.secret_cli(['list', 'demo'], keys=keys, out=out)
        self.assertIn("can't be read", out.getvalue())

    def test_all_accounts_share_the_wait(self):
        sb = self.sb
        rows = [{'id': 'personal'}, {'id': 'work'}]
        with mock.patch.object(sb, 'all_accounts', return_value=rows), \
                mock.patch.object(sb, 'account_wire', side_effect=lambda a, now, status: a), \
                mock.patch.object(sb.threading, 'Thread') as thread, \
                mock.patch.object(sb.time, 'monotonic', side_effect=[1, 1, 26]):
            result = sb.rpc_accounts('accounts', {}, NOW, None)
        self.assertEqual(result['accounts'], rows)
        self.assertEqual(thread.return_value.join.call_args_list, [mock.call(25), mock.call(0)])
