"""No real provider, sign-in, window or server."""
import base64
import os
import time
from pathlib import Path
import struct
import sys
import unittest
from unittest import mock
import zlib

ROOT = Path(__file__).resolve().parents[1]
if not all((ROOT / f).is_file() for f in ('agent/sb.py', 'tests/test_changes.py', 'tests/helpers.py',
                                         'tests/test_rpc.py', 'server/features.py', 'server/changes.py')):
    raise unittest.SkipTest('Requires the helper and server sources')

from tests.test_changes import ChangesBase, SID, SID2


def control(width, active):
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))

    pixels = b'\0' + bytes([220 if active else 50, 70, 120]) * width
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, 1, 8, 2, 0, 0, 0)) +
            chunk(b'IDAT', zlib.compress(pixels)) + chunk(b'IEND', b''))


class Evidence(ChangesBase):
    def setUp(self):
        super().setUp()
        self.launch = self.sb._spawn_detached = mock.Mock()
        self.run_review = self.sb._idea_run = mock.Mock(return_value='CLEAN\nChecked the summary.')
        self.check_account = self.sb._idea_account
        self.ready = self.sb._idea_account = mock.Mock(return_value=dict(id='default', name='Personal'))

    def op(self, op, **fields):
        return self.ask('chat_evidence', op=op, **fields)

    def test_checks_are_local_to_the_exact_project(self):
        path = self.sb.SB_HOME / 'folder-checks.json'
        path.parent.mkdir(parents=True, exist_ok=True)
        self.sb.cfg_write(path, {str(self.top.parent): ['tracked-clean']})
        self.op('checks', ok=False)
        self.sb.cfg_write(path, {str(self.top): ['unknown']})
        self.op('checks', ok=False)
        self.sb.cfg_write(path, {str(self.top): ['tracked-clean', 'whitespace']})
        self.assertIn('tracked-clean · passed', self.op('checks')['checks'])
        self.put('a.txt', 'bad space  \n')
        rows = self.op('checks')['checks']
        self.assertEqual(rows, ['whitespace · failed', 'tracked-clean · failed', 'staged-clean · not checked'])

    def test_only_git_line_ending_notices_are_ignored(self):
        git = mock.Mock(subs=False, cut=False)
        warning = "warning: in the working copy of 'a.txt', LF will be replaced by CRLF the next time Git touches it"
        with mock.patch.object(self.sb, '_change_open', return_value=(git, self.top, None)), \
                mock.patch.object(self.sb, 'plain_json', return_value={str(self.top): ['whitespace']}):
            full = warning.ljust(self.sb.GIT_STDERR_CAP, '\n')
            for message, result in [(full, 'not checked'), (warning, 'failed'), (warning + '\nfatal: cannot read', 'not checked'),
                                    ('error: a file will be replaced by another', 'not checked')]:
                git.run.return_value = (2, b'', message)
                rows = self.sb._folder_checks({}, self.top)['checks']
                self.assertEqual(rows[0], 'whitespace · ' + result)

    def test_empty_review_and_ambiguous_answer(self):
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            self.op('preview', summary='password=private', ok=False)
            self.run_review.return_value = 'CLEAN? I could not check.'
            rid = self.op('preview', summary='New input')['ticket']
            self.op('start', summary='New input', ticket=rid)
            self.sb._idea_worker(SID, rid)
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'answered')

    def test_preview_cancel_changed_revision_and_replay(self):
        self.put('a.txt', 'password=hidden')
        summary = 'Review button\npassword=hidden\n.env'
        # Non-Codex chats cannot use Codex as a reviewer (it cannot turn off its read tools).
        self.assertIn('Claude Code', self.op('status')['unavailable'])
        self.op('preview', summary=summary, ok=False)
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            self.assertNotIn('unavailable', self.op('status'))
            seen = self.op('preview', summary=summary)
            self.assertEqual(seen['preview']['reviewer'], 'Claude Code')
            self.assertNotIn('hidden', seen['preview']['prompt'])
            self.assertNotIn('.env', seen['preview']['prompt'])
            self.assertEqual(self.op('status')['reviews'], [])
            self.launch.assert_not_called()
            self.put('a.txt', 'changed again')
            self.op('start', ticket=seen['ticket'], summary=summary, ok=False)
            self.launch.assert_not_called()
            ticket = self.op('preview', summary=summary)['ticket']
            self.op('start', ticket=ticket, summary='different', ok=False)
            for _ in range(2):
                self.op('start', ticket=ticket, summary=summary)
            self.launch.assert_called_once()
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'running')
            for _ in range(2):
                self.sb._idea_worker(SID, ticket)
            self.run_review.assert_called_once()
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'clean')
            self.assertEqual(self.op('status', sid=SID2)['reviews'], [])

    def test_review_thread_reopens_and_checks_parent_before_start(self):
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            first = self.op('preview', summary='Check the button')['ticket']
            self.op('start', ticket=first, summary='Check the button')
            follow = dict(ref=first, summary='Why?\npassword=hidden')
            self.op('preview', ok=False, **follow)
            self.sb._idea_worker(SID, first)
            self.op('preview', account='other', ok=False, **follow)
            self.op('preview', sid=SID2, ok=False, **follow)
            draft = self.op('preview', **follow)
            self.assertEqual(draft['preview']['parent'], first)
            prompt = draft['preview']['prompt']
            self.assertIn('Check the button', prompt)
            self.assertIn('Checked the summary.', prompt)
            self.assertNotIn('hidden', prompt)
            second = draft['ticket']
            self.op('start', ticket=second, summary=follow['summary'], ok=False)
            for _ in range(2):
                self.op('start', ticket=second, **follow)
            self.sb._idea_worker(SID, second)
            self.assertEqual(self.run_review.call_args.args[-1], prompt)
            self.assertEqual(self.launch.call_count, 2)
            saved = self.op('status')
            self.assertTrue(saved['followups'])
            rows = {r['ticket']: r for r in saved['reviews']}
            self.assertEqual(rows[second]['parent'], first)
            self.assertEqual(rows[second]['question'], 'Why?\n[removed]')
            self.assertIn('Check the button', rows[first]['prompt'])
            self.put('a.txt', 'edited')
            self.op('preview', ok=False, **follow)

    def test_other_direction_failure_and_unavailable(self):
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            result = self.op('preview', summary='Review')
            self.assertEqual(result['preview']['reviewer'], 'Claude Code')
            self.op('start', ticket=result['ticket'], summary='Review')
            self.run_review.side_effect = TimeoutError
            self.sb._idea_worker(SID, result['ticket'])
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'failed')
            for problem in (self.sb.RpcError('Sign in first.'), ValueError()):
                self.ready.side_effect = problem
                self.op('preview', summary='Review', ok=False)
            self.launch.assert_called_once()

    def test_account_checks_run_before_any_provider_message(self):
        with mock.patch.object(self.sb, 'accounts', return_value=[dict(id='default')]), \
                mock.patch.object(self.sb, 'account_status_ask', return_value={'signed_in': False}) as status, \
                mock.patch.object(self.sb, '_claude_exe', return_value='claude'), \
                mock.patch.object(self.sb, 'claude_env', return_value={}), \
                mock.patch.object(self.sb, 'run_tree', return_value=mock.Mock(returncode=0, stdout='--tools')) as cli:
            with self.assertRaises(self.sb.RpcError):
                self.check_account('Claude Code', None)
            cli.assert_not_called()
            status.return_value = dict(signed_in=True, method='claude.ai')
            with self.assertRaises(self.sb.RpcError):
                self.check_account('Claude Code', None)
            self.assertIn('--help', cli.call_args.args[0])
        with self.assertRaises(self.sb.RpcError):
            self.check_account('Codex', None)
        self.run_review.assert_not_called()

    def test_references_are_relative_and_pinned(self):
        self.put('view.py', 'one\ntwo\n')
        self.commit('Add view')
        self.run_review.return_value = 'view.py:2 change this. ../other.py:3'
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            rid = self.op('preview', summary='view.py:2')['ticket']
            self.op('start', summary='view.py:2', ticket=rid)
            self.sb._idea_worker(SID, rid)
            self.assertEqual(self.op('status')['reviews'][0]['links'], ['view.py:2'])
            self.assertIn('two', self.op('line', ref='view.py:2', ticket=rid)['excerpt'])
            self.op('line', ref='view.py:2', ticket=rid, sid=SID2, ok=False)
            self.put('view.py', 'three')
            self.op('line', ref='view.py:2', ticket=rid, ok=False)

    def test_picker_lists_only_single_root_previews_and_saves_nothing(self):
        for name in ['view.png', '.hidden.png', 'other.txt']:
            (self.top / name).write_bytes(control(2, True))
        (self.top / 'folder.png').mkdir()
        # Windows directory listings have a zero link count even for an ordinary file.
        entry = mock.Mock(path=str(self.top / 'view.png'))
        entry.name = 'view.png'
        entry.stat.return_value = mock.Mock(st_nlink=0, st_size=100)
        with mock.patch.object(self.sb, '_change_open', return_value=(True, self.top, None)), \
                mock.patch.object(self.sb.os, 'scandir') as listing:
            listing.return_value.__enter__.return_value = [entry]
            self.assertEqual(self.sb._idea_chat(dict(sid=SID, op='previews'), self.top)['previews'], ['view.png'])
        self.assertEqual(self.op('previews')['previews'], ['view.png'])
        self.assertNotIn('before', self.op('status'))

    def test_revision_change_during_import_does_not_replace_before(self):
        source = self.top / 'preview.png'
        source.write_bytes(control(3, False))
        with mock.patch.object(self.sb, '_idea_revision', side_effect=[(str(self.top), 'a'), (str(self.top), 'b')]):
            self.op('before', source=source.name, description='Test view', ok=False)
        self.assertNotIn('before', self.op('status'))

    def test_lost_review_reply_recovers_by_ticket_without_sending_diff(self):
        self.put('a.txt', 'password=private-change')
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            rid = self.op('preview', summary='Check layout')['ticket']
            self.op('start', summary='Check layout', ticket=rid)
            self.assertEqual(self.op('status')['reviews'][0]['ticket'], rid)
            self.sb._idea_worker(SID, rid)
            self.assertNotIn('private-change', self.run_review.call_args.args[-1])
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'clean')
            self.launch.assert_called_once()

    def test_repeated_start_keeps_uncertain_receipt_and_never_relaunches(self):
        with mock.patch.object(self.sb, 'codex_find', return_value={'cwd': str(self.top)}):
            rid = self.op('preview', summary='Check layout')['ticket']
            row = self.op('start', summary='Check layout', ticket=rid)['review']
            file = self.sb.SB_HOME / 'chat-evidence' / SID / (rid + '.json')
            self.sb.cfg_write(file, dict(row, at=1))
            self.assertEqual(self.op('start', ticket=rid)['review']['state'], 'uncertain')
            self.assertEqual(self.op('status')['reviews'][0]['state'], 'uncertain')
            self.sb.cfg_write(file, dict(row, ticket='0' * 32))
            self.op('start', ticket=rid, ok=False)
            self.sb._idea_worker(SID, rid)
            self.run_review.assert_not_called()
            file.unlink()
            self.op('start', ticket=rid, summary='Check layout', ok=False)
            self.launch.assert_called_once()

    def test_saved_review_and_picture_open_without_preview_files(self):
        root = self.sb.SB_HOME / 'chat-evidence' / SID
        root.mkdir(parents=True, exist_ok=True)
        ticket = 'ab' * 16
        review = dict(ticket=ticket, at=1, state='clean', reviewer='Claude Code', prompt='Review', answer='CLEAN')
        before = dict(png=base64.b64encode(control(3, False)).decode(), size='3 × 1', at=1, description='View')
        self.sb.cfg_write(root / (ticket + '.json'), review)
        self.sb.cfg_write(root / 'pictures.json', dict(before=before, version='cd' * 16))
        status = self.op('status')
        self.assertEqual(status['reviews'], [review])
        self.assertEqual(status['before'], before)
        self.assertEqual(self.op('start', ticket=ticket)['review'], review)
        self.launch.assert_not_called()

    def test_damaged_pictures_can_be_removed_without_hiding_a_review(self):
        root = self.sb.SB_HOME / 'chat-evidence' / SID
        root.mkdir(parents=True, exist_ok=True)
        path = root / 'pictures.json'
        ticket = 'cd' * 16
        review = dict(ticket=ticket, at=1, state='clean', reviewer='Claude Code', prompt='Review', answer='CLEAN')
        self.sb.cfg_write(root / (ticket + '.json'), review)
        path.write_bytes(b'{"before":')
        status = self.op('status')
        self.assertEqual(status['reviews'], [review])
        self.assertIn("Couldn't read", status['pictureError'])
        read = Path.read_bytes
        def denied_read(file):
            if file == path:
                raise PermissionError()
            return read(file)
        with mock.patch.object(Path, 'read_bytes', denied_read):
            denied = self.op('status')
            self.assertIn("Couldn't read", denied['pictureError'])
            self.assertNotIn('version', denied)
            self.op('delete', version=status['version'], ok=False)
        (self.top / 'preview.png').write_bytes(control(3, True))
        self.op('before', source='preview.png', description='Button', ok=False)
        self.op('delete', ok=False)
        path.write_bytes(b'[]')
        self.op('delete', version=status['version'], ok=False)
        self.assertEqual(path.read_bytes(), b'[]')
        self.op('delete', version=self.op('status')['version'])
        self.assertFalse(path.exists())
        self.assertEqual(self.op('status')['reviews'], [review])
        self.launch.assert_not_called()

    def test_old_pair_removal_clears_drafts_without_project_or_baseline(self):
        root = self.sb.SB_HOME / 'chat-evidence' / SID
        root.mkdir(parents=True, exist_ok=True)
        path = root / 'pictures.json'
        draft = root / ('ab' * 16 + '.pngdraft')
        self.sb.cfg_write(path, dict(after=dict(png=base64.b64encode(control(3, True)).decode())))
        self.sb.cfg_write(draft, dict(at=time.time()))
        status = self.op('status')
        self.assertIn('Before is missing', status['pictureError'])
        self.assertIn('after', status)
        self.op('delete', version='')
        self.assertFalse(path.exists())
        self.assertFalse(draft.exists())
        self.launch.assert_not_called()

    def test_replacing_a_damaged_after_clears_the_warning(self):
        source = self.top / 'preview.png'
        source.write_bytes(control(3, False))
        args = dict(source=source.name, description='Button')
        pair = self.op('save', ticket=self.op('before', **args)['ticket'])
        path = self.sb.SB_HOME / 'chat-evidence' / SID / 'pictures.json'
        self.sb.cfg_write(path, dict(before=pair['before'], after=False, version=pair['version']))
        self.assertIn('pictureError', self.op('status'))
        source.write_bytes(control(3, True))
        saved = self.op('save', ticket=self.op('after', **args)['ticket'], version=pair['version'])
        self.assertNotIn('pictureError', saved)
        self.assertEqual(saved['before'], pair['before'])
        self.assertEqual(saved['after'], self.op('status')['after'])

    def test_bad_draft_cannot_replace_a_saved_picture(self):
        source = self.top / 'preview.png'
        source.write_bytes(control(3, False))
        args = dict(source=source.name, description='Button')
        pair = self.op('save', ticket=self.op('before', **args)['ticket'])
        draft = self.op('after', **args)
        rid = draft['ticket']
        file = self.sb.SB_HOME / 'chat-evidence' / SID / (rid + '.pngdraft')
        for bad in (dict(at=1), dict(at=None), dict(at=10**11), dict(side='before2'),
                    dict(png=''), dict(png='AAAA'), dict(png='not base64'), dict(size='wrong')):
            self.sb.cfg_write(file, dict(draft['draft'], **bad))
            self.op('save', ticket=rid, version=pair['version'], ok=False)
            self.assertEqual(self.op('status')['version'], pair['version'])

    def test_cleanup_without_reopening_a_chat(self):
        root = self.sb.SB_HOME / 'chat-evidence' / SID
        root.mkdir(parents=True, exist_ok=True)
        now = time.time()
        expired = root / ('a' * 32 + '.clipdraft')
        fresh = root / ('b' * 32 + '.clipdraft')
        saved = root / 'saved.clip'
        other = root / 'mine.clipdraft'
        partial = root / ('c' * 32 + '.clipwriting')
        partial.write_bytes(b'incomplete')
        for file in (expired, fresh, saved, other, partial):
            file.touch()
            if file != fresh:
                os.utime(file, (now - 901, now - 901))
        self.sb.prune_by_age(now)
        self.assertFalse(expired.exists())
        self.assertFalse(partial.exists())
        self.assertTrue(all(f.exists() for f in (fresh, saved, other)))

    def test_status_and_background_cleanup_respect_ticket_and_clip_time(self):
        source = self.top / 'preview.mp4'
        source.write_bytes(b'\0\0\0\x18ftypisom' + bytes(128))
        clip = self.op('clip-preview', source=source.name)['clip']
        root = self.sb.SB_HOME / 'chat-evidence' / SID
        live = root / (clip['ticket'] + '.clipdraft')
        others = [root / name for name in ('mine.clipdraft', 'mine.pngdraft', 'mine.preview', 'c' * 32 + '.clipdraft')]
        for path in others:
            path.write_bytes(b'keep')
        for path in others + [live]:
            os.utime(path, (1, 1))
        self.op('status')
        self.sb.prune_by_age(time.time())
        self.assertTrue(live.exists())
        self.sb.prune_by_age(clip['at'] + 901)
        self.assertFalse(live.exists())
        self.assertTrue(all(path.read_bytes() == b'keep' for path in others))

    def test_old_incomplete_clip_expires_but_cannot_be_saved(self):
        source = self.top / 'preview.mp4'
        source.write_bytes(b'1234ftyp' + bytes(32))
        clip = self.op('clip-preview', source=source.name)['clip']
        draft = self.sb.SB_HOME / 'chat-evidence' / SID / (clip['ticket'] + '.clipdraft')
        draft.write_bytes(draft.read_bytes()[:-1])
        self.op('clip-save', ticket=clip['ticket'], ok=False)
        os.utime(draft, (1, 1))
        self.sb.prune_by_age(clip['at'] + 901)
        self.assertFalse(draft.exists())

    def test_clip_chunks_are_pinned_to_chat_and_version(self):
        source = self.top / 'preview.mp4'
        data = b'\0\0\0\x18ftypisom' + bytes(900000)
        source.write_bytes(data)
        draft = self.op('clip-preview', source=source.name)['clip']
        ticket = draft['ticket']
        self.assertIsNone(self.op('status')['clip'])
        self.op('clip-read', sid=SID2, ticket=ticket, ref='0', ok=False)
        self.op('clip-save', sid=SID2, ticket=ticket, ok=False)
        first = base64.b64decode(self.op('clip-read', ticket=ticket, ref='0')['chunk'])
        self.assertLess(len(first), len(data))
        stale = self.op('clip-preview', source=source.name)['clip']['ticket']
        self.op('clip-save', ticket=ticket)
        self.assertEqual(self.op('clip-save', ticket=ticket)['clip'], draft)
        self.op('clip-save', ticket=stale, ok=False)
        self.op('clip-discard', ticket=stale)
        self.op('clip-read', ticket=stale, ref='0', ok=False)
        source.write_bytes(b'changed')
        self.assertEqual(self.op('status')['clip'], draft)
        self.assertIsNone(self.op('status', sid=SID2)['clip'])
        last = self.op('clip-read', ticket=ticket, ref=str(len(first)))['chunk']
        self.assertEqual(first + base64.b64decode(last), data)
        for bad in ('-1', '1.5', str(len(data))):
            self.op('clip-read', ticket=ticket, ref=bad, ok=False)
        self.op('clip-delete', ticket=stale, ok=False)
        self.op('clip-delete', ticket=ticket)
        self.op('clip-read', ticket=ticket, ref='0', ok=False)
        self.assertIsNone(self.op('status')['clip'])
        self.assertEqual(source.read_bytes(), b'changed')
        self.launch.assert_not_called()

    def test_clip_storage_failure_keeps_old_copy_and_pair(self):
        source = self.top / 'view.mp4'
        source.write_bytes(b'1234ftyp' + bytes(32))
        (self.top / 'preview.png').write_bytes(control(3, False))
        picture = self.op('before', source='preview.png', description='Light')
        pair = self.op('save', ticket=picture['ticket'])
        original = self.op('clip-preview', source=source.name)['clip']
        self.op('clip-save', ticket=original['ticket'])
        new = self.op('clip-preview', source=source.name)['clip']
        replace = Path.replace
        def no_space(path, target):
            if path.suffix == '.clipdraft':
                raise OSError('full')
            return replace(path, target)
        with mock.patch.object(Path, 'replace', no_space):
            self.op('clip-save', ticket=new['ticket'], ok=False)
        self.assertEqual(self.op('status')['clip'], original)
        self.op('clip-delete', ticket=original['ticket'])
        self.op('clip-read', ticket=new['ticket'], ref='0', ok=False)
        self.assertEqual(self.op('status')['version'], pair['version'])

    def test_clip_filename_guidance_keeps_the_original_name_private(self):
        name = 'Screen Recording at 12.34.56.mov'
        error = self.op('clip-preview', source=name, ok=False)['error']
        self.assertIn('preview.mov', error)
        self.assertNotIn(name, error)

    def test_clip_limits_expiry_and_revision(self):
        for name in ('../view.mov', '/view.mp4', 'view.html', 'view.mov'):
            self.op('clip-preview', source=name, ok=False)
        for name, header in [('view.MOV', b'1234moov'), ('view.webm', b'\x1aE\xdf\xa3webm')]:
            p = self.top / name
            p.write_bytes(b'incorrect format')
            self.op('clip-preview', source=name, ok=False)
            p.write_bytes(header + bytes(32))
            with mock.patch.object(self.sb, 'UPLOAD_MAX', 20):
                self.op('clip-preview', source=name, ok=False)
            with mock.patch.object(self.sb, '_idea_revision', side_effect=[(str(self.top), 'a'), (str(self.top), 'b')]):
                self.op('clip-preview', source=name, ok=False)
            ticket = self.op('clip-preview', source=name)['clip']['ticket']
            with mock.patch.object(self.sb, '_idea_recent', return_value=False):
                self.op('clip-save', ticket=ticket, ok=False)
            self.op('clip-discard', ticket=ticket)
            self.assertFalse((self.sb.SB_HOME / 'chat-evidence' / SID / (ticket + '.clipdraft')).exists())

    def test_pair_discard_wrong_chat_reconnect_and_delete(self):
        source = self.top / 'preview.png'
        args = dict(source=source.name, description='Button in dark mode')
        self.assertIn('No Before picture', self.op('after', ok=False, **args)['error'])
        self.assertIn('Preview missing', self.op('before', ok=False, **args)['error'])
        self.op('before', source='../preview.png', ok=False)
        source.write_bytes(control(3, False))
        ticket = self.op('before', **args)['ticket']
        self.op('discard', ticket=ticket)
        self.op('save', ticket=ticket, ok=False)
        ticket = self.op('before', **args)['ticket']
        self.op('save', ticket=ticket, sid=SID2, ok=False)
        pair = self.op('save', ticket=ticket)
        source.write_bytes(control(4, True))
        after = self.op('after', **args)
        self.op('save', ticket=after['ticket'], version=pair['version'])
        saved = self.op('status')
        self.assertNotEqual(saved['before']['size'], saved['after']['size'])
        self.assertEqual(base64.b64decode(saved['before']['png']), control(3, False))
        self.assertEqual(base64.b64decode(saved['after']['png']), control(4, True))
        self.assertNotIn('before', self.op('status', sid=SID2))
        self.op('delete', version=pair['version'], ok=False)
        self.op('delete', version=saved['version'])
        self.assertNotIn('after', self.op('status'))
        self.assertEqual(source.read_bytes(), control(4, True))
        self.launch.assert_not_called()

    def test_no_space_or_permission(self):
        (self.top / 'preview.png').write_bytes(control(2, True))
        for exc in (PermissionError(), OSError(28, 'Full')):
            with mock.patch.object(self.sb, 'cfg_write', side_effect=exc):
                failed = self.op('before', source='preview.png', description='Light', ok=False)
                self.assertIn('free space and folder access', failed['error'])
        self.assertNotIn('before', self.op('status'))

    def test_server_blocks_non_app_and_strips_untrusted_fields(self):
        with mock.patch.object(sys, 'path', [str(ROOT / 'server')] + sys.path):
            try:
                import features
                import changes
            except ModuleNotFoundError as exc:
                self.skipTest('Server dependency missing: ' + exc.name)
        feat = mock.Mock()
        feat.app._by_person.side_effect = PermissionError
        with self.assertRaises(PermissionError):
            features.Features.post(feat, '/api/chat-evidence', {}, 'chat')
        feat.changes.evidence.assert_not_called()
        route = mock.Mock()
        route.app._machine.return_value = '1'
        route.app.fleet.state = {'1': {'features': ['chat_evidence']}}
        changes.Changes.evidence(route, dict(op='before', sid=SID, command='ignored', cwd='ignored'))
        route._ask.assert_called_once_with('1', dict(op='before', sid=SID, verb='chat_evidence'))

    def test_long_file_paths_survive_redaction_and_corrupt_json_is_skipped(self):
        text = '\n'.join([
            'Changed native/crates/sb-desktop/src/changes_view.rs:152',
            'Changed ios/App/V4/ChatEvidenceView.swift:85',
            'tok ' + 'A' * 36,
            'b64 AbCdEfGhIjKlMnOpQrStUvWxYz012345/6789==',
            'sk-1234567890abcdef',
            '.env',
        ])
        clean = self.sb._idea_summary(text).splitlines()
        self.assertIn('native/crates/sb-desktop/src/changes_view.rs:152', clean[0])
        self.assertIn('ios/App/V4/ChatEvidenceView.swift:85', clean[1])
        self.assertEqual(clean[2:], ['[removed]'] * 4)
        bad = self.sb.SB_HOME / 'chat-evidence' / SID / ('a' * 32 + '.json')
        bad.parent.mkdir(parents=True, exist_ok=True)
        bad.write_text('{broken', encoding='utf-8')
        self.assertEqual(self.op('status')['reviews'], [])

    def test_windows_case_mismatch_png_still_loads(self):
        source = self.top / 'preview.png'
        source.write_bytes(control(3, False))
        real_resolve = Path.resolve

        def win_resolve(path_obj, *a, **kw):
            r = real_resolve(path_obj, *a, **kw)
            return r.with_name(r.name.upper()) if r.name == 'preview.png' else r

        with mock.patch.object(Path, 'resolve', win_resolve), \
                mock.patch.object(self.sb.os.path, 'normcase', lambda s: s.lower()):
            got = self.sb._idea_png(str(self.top), 'preview.png')
        self.assertEqual(got['source'], 'preview.png')
