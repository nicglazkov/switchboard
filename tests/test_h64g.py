"""Helper search snapshots, pending chat names, parallel attachments and setup lists."""
import tempfile
import unittest
from pathlib import Path
from unittest import mock

if not (Path(__file__).resolve().parents[1] / 'agent' / 'sb.py').is_file():
    raise unittest.SkipTest('Helper source is missing')
from tests.helpers import fresh_sb
from tests import test_search


class SearchSnapshot(test_search.SearchBase):
    def test_index_changes_between_results_and_snippets(self):
        self.chat(test_search.SID_1, [test_search.said('user', 'marigold')])
        before = self.find('marigold')['chats']
        self.assertTrue(before[0]['hits'])
        reader = self.sb.search_open()
        writer = self.sb.search_open()
        self.addCleanup(reader.close)
        self.addCleanup(writer.close)
        proxy = mock.Mock(wraps=reader)
        changed = []

        def execute(sql, *args):
            if sql.startswith('SELECT fts.rowid FROM fts'):
                writer.execute("INSERT INTO fts(fts, rowid, text) SELECT 'delete', id, text FROM said")
                changed.append(True)
            return reader.execute(sql, *args)

        proxy.execute.side_effect = execute
        with mock.patch.object(self.sb, 'search_open', return_value=proxy), mock.patch.object(self.sb, 'search_pass', return_value=None):
            self.assertEqual(self.find('marigold')['chats'], before)
        self.assertEqual(changed, [True])


class HelperFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.sb = fresh_sb(tmp.name)

    def test_carry_does_not_overwrite_a_simultaneous_rename(self):
        sb = self.sb
        names, pending, _ = sb._names_files()
        sb._jput(names, {'old': 'Personal', 'new': 'Work'})
        with mock.patch.object(sb, 'given_name', side_effect=['Personal', None]):
            sb.carry_name('old', 'new')
        self.assertEqual(sb.given_name('new'), 'Work')
        self.assertNotIn('new', sb._jdict(pending))

    def test_busy_transcript_keeps_queued_name_for_next_poll(self):
        sb = self.sb
        pending = sb._names_files()[1]
        sb._jput(pending, {'chat': 'Work'})
        with mock.patch.object(sb, 'find_any_session', return_value=('chat.jsonl', {})), \
                mock.patch.object(sb, '_write_title', side_effect=[PermissionError(), None]) as write:
            sb.flush_names([])
            self.assertEqual(sb._jdict(pending), {'chat': 'Work'})
            sb.flush_names([])
            self.assertEqual(write.call_count, 2)
            self.assertEqual(sb._jdict(pending), {})

    def test_neighbor_finishes_during_upload_scan(self):
        root = self.sb.uploads_root()
        with mock.patch.object(Path, 'glob', return_value=[root / '.part-finished']):
            result = self.sb.rpc_upload({'id': 'a' * 32, 'offset': 0, 'size': 1, 'data': 'YQ==', 'last': True, 'name': 'a.txt'})
        self.assertEqual(Path(result['path']).read_bytes(), b'a')

    def test_retry_replaces_its_own_bytes_without_evicting_another_file(self):
        sb = self.sb
        with mock.patch.object(sb, 'UPLOAD_PARTS_MAX', 6):
            for uid in ('a', 'b', 'b'):
                sb.rpc_upload({'id': uid * 32, 'offset': 0, 'size': 3, 'data': 'YWI='})
        self.assertEqual((sb.uploads_root() / ('.part-' + 'a' * 32)).read_bytes(), b'ab')

    def test_invalid_port_does_not_break_tool_list(self):
        info = self.sb.mcp_server_info('tool', {'url': 'https://example.invalid:bad'}, 'user')
        self.assertEqual(info['url'], self.sb.REDACTED)

    def test_only_read_the_start_of_each_agent_file(self):
        stream = mock.mock_open(read_data='---\nname: Work\n---\n')
        with mock.patch.object(Path, 'glob', return_value=[Path('a.md')]), \
                mock.patch.object(Path, 'is_file', return_value=True), mock.patch.object(Path, 'open', stream):
            self.assertEqual(self.sb._md_names('agents')[0]['name'], 'Work')
        stream().read.assert_called_once_with(4000)
