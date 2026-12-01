"""A chat is started again in the folder it was started in, not wherever its last `cd` left it.

A chat once ran `cd notes-folder && ...` and never came back. Every fresh start after that began inside the notes
folder, and Claude Code keys computer use (and a folder's servers and trust) by the exact folder, so each new part
came up without computer use although the chat's own folder had it on."""
import json, os, shutil
from pathlib import Path
from tests.helpers import user, assistant, entry, write_transcript
from tests.test_jobs import JobBase
from tests.test_rpc import NOW, SID_A


class ChatHomeTest(JobBase):
    def setUp(self):
        super().setUp()
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.proj = self.root / 'proj'
        self.notes = self.proj / '.notes'
        self.notes.mkdir()

    def wandering(self, sid, start, end):
        """A transcript that starts in `start` and whose last command left it in `end`."""
        rows = [entry('bridge-session', '2026-10-01T00:00:00Z', bridgeSessionId='cse_X', sessionId=sid),
                dict(user('2026-10-01T00:00:01Z', 'first thing I asked'), cwd=str(start)),
                dict(assistant('2026-10-01T00:00:05Z', 'ok', usage={'input_tokens': 1000}), cwd=str(start)),
                dict(user('2026-10-01T00:01:01Z', 'and then'), cwd=str(end)),
                dict(assistant('2026-10-01T00:01:05Z', 'done', usage={'input_tokens': 1000}), cwd=str(end)),
                {'type': 'ai-title', 'aiTitle': 'A title', 'sessionId': sid}]
        p = write_transcript(self.cdir / 'projects' / 'p1', rows, name=f'{sid}.jsonl')
        os.utime(p, (NOW - 60, NOW - 60))
        return p

    def launched_in(self, verb):
        self.job({'verb': verb, 'sid': SID_A})
        self.drain()
        return Path(self.launched[-1]['cwd'])

    def test_fresh_start_goes_back_to_the_folder_the_chat_started_in(self):
        self.wandering(SID_A, self.proj, self.notes)
        self.assertEqual(self.launched_in('fresh'), self.proj)

    def test_resume_goes_back_to_the_folder_the_chat_started_in(self):
        self.wandering(SID_A, self.proj, self.notes)
        self.assertEqual(self.launched_in('resume'), self.proj)

    def test_a_chat_that_stayed_put_starts_where_it_was(self):
        self.wandering(SID_A, self.proj, self.proj)
        self.assertEqual(self.launched_in('fresh'), self.proj)

    def test_a_worktree_the_chat_entered_is_kept(self):
        wt = self.proj / '.claude' / 'worktrees' / 'fix'
        wt.mkdir(parents=True)
        (wt / '.git').write_text('gitdir: elsewhere\n')
        sub = wt / 'src'
        sub.mkdir()
        self.wandering(SID_A, self.proj, sub)
        self.assertEqual(self.launched_in('fresh'), sub)

    def test_a_folder_outside_the_starting_one_is_kept(self):
        other = self.root / 'other'
        other.mkdir()
        self.wandering(SID_A, self.proj, other)
        self.assertEqual(self.launched_in('fresh'), other)

    def test_a_chat_already_started_in_a_hidden_notes_folder_comes_back_up_on_a_fresh_start(self):
        # an earlier fresh start followed the stray cd: this part's transcript begins in the notes folder
        self.cjson.write_text(json.dumps({'projects': {self.sb.trust_key(self.proj): {'hasTrustDialogAccepted': True}}}))
        self.wandering(SID_A, self.notes, self.notes)
        self.assertEqual(self.launched_in('fresh'), self.proj)

    def test_but_a_resume_of_it_stays_with_its_transcript(self):
        self.cjson.write_text(json.dumps({'projects': {self.sb.trust_key(self.proj): {'hasTrustDialogAccepted': True}}}))
        self.wandering(SID_A, self.notes, self.notes)
        self.assertEqual(self.launched_in('resume'), self.notes)

    def test_a_hidden_folder_is_kept_when_claude_never_worked_in_the_one_above(self):
        self.wandering(SID_A, self.notes, self.notes)
        self.assertEqual(self.launched_in('fresh'), self.notes)

    def test_a_hidden_folder_that_is_its_own_checkout_is_kept(self):
        self.cjson.write_text(json.dumps({'projects': {self.sb.trust_key(self.proj): {}}}))
        (self.notes / '.git').mkdir()
        self.wandering(SID_A, self.notes, self.notes)
        self.assertEqual(self.launched_in('fresh'), self.notes)

    def test_a_chat_started_in_the_home_folder_stays_in_the_project_it_moved_to(self):
        self.sb._is_home = lambda p: Path(p) == self.root
        self.wandering(SID_A, self.root, self.proj)
        self.assertEqual(self.launched_in('fresh'), self.proj)

    def test_computer_use_finds_the_chats_folder_when_the_subfolder_is_gone(self):
        self.wandering(SID_A, self.proj, self.notes)
        shutil.rmtree(self.notes)
        seen = []
        self.sb._computer_use = lambda: {'supported': True}
        self.sb.set_computer_use = lambda cwd, on: seen.append(Path(cwd)) or True
        self.sb.computer_use_on = lambda cwd, cj=None: True
        self.assertTrue(self.sb.rpc({'verb': 'computer_use', 'sid': SID_A, 'on': True}, NOW, agents=[])['ok'])
        self.assertEqual(seen, [self.proj])

    def test_computer_use_is_set_for_the_folder_the_chat_starts_in_again(self):
        self.wandering(SID_A, self.proj, self.notes)
        seen = []
        self.sb._computer_use = lambda: {'supported': True}
        self.sb.set_computer_use = lambda cwd, on: seen.append((Path(cwd), on)) or True
        self.sb.computer_use_on = lambda cwd, cj=None: True
        r = self.sb.rpc({'verb': 'computer_use', 'sid': SID_A, 'on': True}, NOW, agents=[])
        self.assertTrue(r['ok'], r)
        self.assertEqual(seen, [(self.proj, True)])
        self.assertEqual(Path(r['folder']), self.proj)
