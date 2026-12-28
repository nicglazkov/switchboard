"""Only a denied fixture link can excuse a Windows link check."""
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

from tests import helpers


def failure(code):
    exc = OSError('link creation failed')
    exc.winerror = code
    return exc


class WindowsLinkChecks(unittest.TestCase):
    def test_exact_link_and_type_are_tried_after_a_denial(self):
        create = mock.Mock(side_effect=[failure(1314), None, failure(5)])
        with mock.patch.object(helpers, 'os', SimpleNamespace(name='nt', symlink=create)):
            with self.assertRaises(unittest.SkipTest):
                helpers.fixture_symlink('notes', 'first')
            helpers.fixture_symlink('work', 'second', target_is_directory=True)
            with self.assertRaises(unittest.SkipTest):
                helpers.fixture_symlink('notes', 'last')
        self.assertEqual(create.call_args_list, [
            mock.call('notes', 'first', target_is_directory=False),
            mock.call('work', 'second', target_is_directory=True),
            mock.call('notes', 'last', target_is_directory=False),
        ])

    def test_unexpected_errors_reach_the_test(self):
        for platform, code in [('nt', 2), ('nt', 183), ('nt', None), ('posix', 5)]:
            exc = failure(code)
            with self.subTest(platform=platform, code=code), mock.patch.object(
                    helpers, 'os', SimpleNamespace(name=platform, symlink=mock.Mock(side_effect=exc))):
                with self.assertRaises(OSError) as got:
                    helpers.fixture_symlink('file', 'link')
                self.assertIs(got.exception, exc)

    def test_junction_creation_and_verification_failures_are_distinct(self):
        create = mock.Mock(side_effect=[failure(5), failure(3), None, None, None])
        with tempfile.TemporaryDirectory() as parent, mock.patch.dict(
                sys.modules, {'_winapi': SimpleNamespace(CreateJunction=create)}), mock.patch.object(
                helpers, 'os', SimpleNamespace(name='nt')), mock.patch.object(
                Path, 'samefile', side_effect=[False, failure(5), True]):
            for error in (unittest.SkipTest, OSError, AssertionError, OSError):
                with self.assertRaises(error):
                    helpers.require_junction(parent)
            helpers.require_junction(parent)
            self.assertEqual(create.call_count, 5)

    def test_picker_omits_both_names_of_a_hard_link(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.dict(os.environ):
            top = Path(folder)
            sb = helpers.fresh_sb(top)
            first = top / 'first.png'
            first.write_bytes(b'preview')
            (top / 'single.png').write_bytes(b'preview')
            try:
                os.link(first, top / 'second.png')
            except OSError as e:
                if os.name != 'nt' or getattr(e, 'winerror', None) not in (1, 5, 50):
                    raise
                self.skipTest(f'Windows denied this hard link (error {e.winerror}).')
            with mock.patch.object(sb, '_change_open', return_value=(True, top, None)):
                reply = sb._idea_chat(dict(sid='0a0a0a0a-1111-2222-3333-444444444444', op='previews'), top)
            self.assertEqual(reply['previews'], ['single.png'])
