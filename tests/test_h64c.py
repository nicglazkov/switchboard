"""Helper recovery when a file or endpoint changes during a read."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest import mock

from tests.helpers import fresh_sb


class HelperRecovery(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.sb = fresh_sb(self.root)

    def test_replaced_settings_with_same_length_and_timestamp(self):
        p = self.root / 'settings.json'
        p.write_text('{"x":1}', encoding='utf-8')
        original = self.sb.cfg_read(p)
        st = p.stat()
        other = self.root / 'new.json'
        other.write_text('{"x":2}', encoding='utf-8')
        os.utime(other, ns=(st.st_atime_ns, st.st_mtime_ns))
        if other.stat().st_ino == st.st_ino:
            self.skipTest('Filesystem does not distinguish file IDs')
        other.replace(p)
        with self.assertRaises(self.sb.CfgChanged):
            self.sb.cfg_write(p, original)
        self.assertEqual(self.sb.cfg_read(p), {'x': 2})

    def test_unknown_folder_tie_never_picks_a_plan(self):
        p = self.sb.accounts_file()
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text('{"accounts": [', encoding='utf-8')
        with self.assertRaises(ValueError):
            self.sb.resolve_account(None, self.root)
        p.write_text(json.dumps({'accounts': [{'id': 'work', 'home': str(self.root / 'work'),
                                               'folders': [str(self.root)]}]}), encoding='utf-8')
        self.assertEqual(self.sb.resolve_account(None, self.root), 'work')
        p.write_text('[]', encoding='utf-8')
        self.assertEqual(self.sb.accounts_load()['accounts'][0]['id'], 'work')
        with self.assertRaises(ValueError):
            self.sb.resolve_account(None, self.root)
        self.assertEqual(self.sb.resolve_account('default', self.root), 'default')

    def test_account_edits_cannot_replace_an_unreadable_list(self):
        p = self.sb.accounts_file()
        p.parent.mkdir(parents=True, exist_ok=True)
        for raw in ('[]', '{', '{}', '{"accounts":{"work":{}}}', '{"v":1}'):
            p.write_text(raw, encoding='utf-8')
            with self.assertRaises(self.sb.RpcError):
                self.sb.accounts_update(lambda rows: rows + [{'id': 'default'}])
            self.assertEqual(p.read_text(encoding='utf-8'), raw)
            with self.assertRaises(ValueError):
                self.sb.resolve_account(None, self.root)
        p.with_name(p.name + '.bak').write_text('{"accounts":[]}', encoding='utf-8')
        p.write_text('{', encoding='utf-8')
        self.sb.accounts_update(lambda rows: rows + [{'id': 'default'}])
        self.assertEqual(json.loads(p.read_text(encoding='utf-8'))['accounts'], [{'id': 'default'}])

    def test_registry_recovery_keeps_routing_paused_until_the_save_succeeds(self):
        p = self.sb.accounts_file()
        self.sb.accounts_update(lambda rows: rows)
        self.assertEqual(json.loads(p.read_text())['accounts'], [])
        bak = p.with_name(p.name + '.bak')
        saved = {'accounts': [{'id': 'work', 'name': 'Work', 'home': str(self.root / 'work')}]}
        bak.write_text(json.dumps(saved), encoding='utf-8')
        for raw in ('{', '{"accounts":{}}'):
            p.write_text(raw, encoding='utf-8')
            with mock.patch.object(self.sb, '_write_then_replace', side_effect=OSError):
                with self.assertRaises(self.sb.RpcError):
                    self.sb.accounts_update(lambda rows: rows)
            self.assertEqual(p.read_text(), raw)
            self.assertTrue(self.sb.accounts_load()['unread'])
            rows = self.sb.accounts_update(lambda rows: rows)
            self.assertEqual([r['id'] for r in rows], ['work'])
            self.assertEqual(json.loads(bak.read_text(encoding='utf-8')), saved)

    def test_partial_catalog_cannot_replace_a_later_choice(self):
        body = {'data': [{'id': 'one'}], 'has_more': True}
        self.assertEqual(self.sb.endpoint_models(body), [])
        body['has_more'] = False
        self.assertEqual(self.sb.endpoint_models(body)[0]['model'], 'one')

    def test_old_catalog_does_not_change_an_edited_account(self):
        before = {'preset': 'custom', 'models': {'default': 'one'}}
        after = {'preset': 'custom', 'models': {'default': 'two'}}
        with mock.patch.object(self.sb, 'account_get', side_effect=[{'endpoint': before}, {'endpoint': after}]), \
                mock.patch.object(self.sb, 'account_key_get', return_value='fake'), \
                mock.patch.object(self.sb, 'accounts_update') as save, mock.patch.object(self.sb, '_jput') as cache:
            self.assertIsNone(self.sb.endpoint_models_refresh('work', get=lambda *args: (200, {'data': [{'id': 'one'}]})))
            save.assert_not_called()
            cache.assert_not_called()

    def test_same_length_transcript_replacement_keeps_scheduled_chat_alive(self):
        p = self.root / 'chat.jsonl'
        cache = {}
        p.write_bytes(b'{"name":"CronDelete"}\n')
        self.assertFalse(self.sb.has_schedule(p, cache))
        p.write_bytes(b'{"name":"CronCreate"}\n')
        self.assertTrue(self.sb.has_schedule(p, cache))
        self.assertTrue(self.sb.has_schedule(p, cache))

    def test_account_edit_while_waiting_for_lock_keeps_picker(self):
        row = {'id': 'work', 'home': str(self.root / 'work'),
               'endpoint': {'preset': 'custom', 'models': {'default': 'one'}}}
        update = self.sb.accounts_update
        update(lambda rows: [row])

        def edit_first(change):
            update(lambda rows: [dict(row, endpoint={'preset': 'custom', 'picker': ['two']})])
            return update(change)

        with mock.patch.object(self.sb, 'accounts_update', edit_first), \
                mock.patch.object(self.sb, 'account_key_get', return_value='fake'):
            result = self.sb.endpoint_models_refresh('work', get=lambda *args: (200, {'data': [{'id': 'three'}]}))
        self.assertIsNone(result)
        self.assertEqual([r['model'] for r in self.sb.endpoint_model_list('work')], ['two'])

    def test_replaced_registry_with_same_length_and_timestamp(self):
        p = self.sb.accounts_file()
        p.parent.mkdir(parents=True, exist_ok=True)
        data = json.dumps({'accounts': [{'id': 'work', 'home': str(self.root / 'account')}]})
        p.write_text(data, encoding='utf-8')
        self.assertEqual(self.sb.accounts_load()['accounts'][0]['id'], 'work')
        st = p.stat()
        other = p.with_suffix('.new')
        other.write_text(data.replace('"work"', '"home"'), encoding='utf-8')
        os.utime(other, ns=(st.st_atime_ns, st.st_mtime_ns))
        if other.stat().st_ino == st.st_ino:
            self.skipTest('Filesystem does not distinguish file IDs')
        other.replace(p)
        self.assertEqual(self.sb.accounts_load()['accounts'][0]['id'], 'home')
