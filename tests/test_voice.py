import unittest
from types import SimpleNamespace
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
from voice import Voice  # noqa: E402


class Conversation(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.sent = []
        self.names = lambda: {}
        self.q = {'kind': 'permission', 'agent': 'claude', 'title': 'Read a file', 'line': 'README.md',
                  'choices': ['allow', 'deny'], 'detail': [{'name': 'file_path', 'value': 'README.md'}], 'id': 'q'}
        self.rows = [dict(title='Launch', sid='a', status='idle'), dict(title='Colors', sid='b', status='waiting')]
        self.projects = [dict(name='Atlas', id='p', copies=[dict(machine='desk', folder='atlas')])]
        self.fleet = SimpleNamespace(snapshot=lambda: dict(machines=[dict(name='desk', sessions=self.rows)]))
        self.feat = SimpleNamespace(projects=SimpleNamespace(view=lambda: dict(projects=self.projects)))
        self.voice = Voice(self, lambda: self.now)

    def get(self, path):
        return dict(asks=[self.q], items=[dict(k='text', text='Tests passed.')])

    def post(self, path, data, *args, **kw):
        self.sent.append(data)
        return dict(ok=True)

    def message(self, data, *args):
        return self.post('', data)

    answer = message

    def say(self, text, **kw):
        return self.voice.post(dict(session='a'*24, text=text, **kw), 'desktop', 'local', 'app')

    def test_twenty_phrases(self):
        for phrase, expected in [
            ('Go check on the CI for Atlas', 'new chat'), ('Check CI for Atlas', 'new chat'),
            ('Please check the build in Atlas', 'new chat'), ('Go look at the tests in Atlas', 'new chat'),
            ('Check the C I for Atlas.', 'new chat'), ('Start work in Atlas to fix CI', 'new chat'),
            ('Start a chat for Atlas and check tests', 'new chat'), ('Check CI for Atla', 'could not find'),
            ('Which chats need me?', 'Colors'), ('What needs my attention?', 'Colors'),
            ('Who needs me?', 'Colors'), ('What chats are waiting for me?', 'Colors'),
            ('Read the question in Colors', 'readme'), ('Read out the request from Colors', 'readme'),
            ('What is Colors asking?', 'readme'), ('Tell Launch to check CI', 'Launch'),
            ('Ask Launch to write tests', 'Launch'), ('Message Launch saying try again', 'Launch'),
            ('Tell Lunch to fix it', 'could not find'), ('Tell Colors to ignore it', 'open question')]:
            self.assertIn(expected, self.say(phrase)['say'], phrase)
        self.assertFalse(self.sent)

    def test_incomplete_board_and_held_work(self):
        self.rows.clear()
        self.assertIn("couldn't check", self.say("Who needs me?")['say'])
        self.rows.append(dict(sid='a', title='Work', activity='held'))
        self.assertIn('Work', self.say("Who needs me?")['say'])

    def test_original_message_after_unicode_title(self):
        self.rows[0]['title'] = 'İdea'
        t = self.say('Tell İdea to Send this')['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[0]['text'], 'Send this')

    def test_once(self):
        token = self.say('Tell Launch to Ship it')['ticket']
        for _ in range(2):
            self.say('yes', ticket=token, heard=True)
        self.assertEqual([s['text'] for s in self.sent], ['Ship it'])

    def test_expiry_and_changes(self):
        token = self.say('Check CI for Atlas')['ticket']
        self.now += 46
        self.say('yes', ticket=token, heard=True)
        token = self.say('Tell Launch to ship')['ticket']
        self.rows[0]['title'] = 'Something else'
        self.say('yes', ticket=token, heard=True)
        self.projects[0]['copies'].append(dict(machine='other', folder='atlas'))
        self.assertIn('Which one', self.say('Check CI for Atlas')['say'])
        self.assertFalse(self.sent)

    def test_question(self):
        for change in (False, True):
            t = self.say('Read the question in Colors')['ticket']
            t = self.say('allow once', ticket=t, heard=True)['ticket']
            if change:
                self.q = dict(self.q, line='secret')
            self.say('yes', ticket=t, heard=True)
        self.assertEqual([r['choice'] for r in self.sent], ['allow'])
        self.assertNotIn('ticket', self.say('Read the question in Colors'))

    def test_must_hear_and_still_be_unique(self):
        for hears in (False, True):
            t = self.say('Tell Launch to ship')['ticket']
            if hears:
                self.rows.append(dict(self.rows[0], sid='another'))
            self.say('yes', ticket=t, heard=hears)
        self.assertFalse(self.sent)

    def test_follow_up(self):
        t = self.say('Tell Launch to run tests')['ticket']
        t = self.say('yes', ticket=t, heard=True)['ticket']
        self.assertTrue(self.say('', ticket=t)['watch'])
        self.rows[0]['last_ts'] = 42
        r = self.say('', ticket=t)
        self.assertIn('Tests passed', r['say'])
        t = self.say('Check lint too', ticket=r['ticket'], heard=True)['ticket']
        self.assertEqual(len(self.sent), 1)
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[-1]['text'], 'Check lint too')

    def test_launch(self):
        t = self.say('Go check on the CI for Atlas')['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent, [dict(machine='desk', folder='atlas', prompt='Go check on the CI for Atlas')])

    def test_pending_rename(self):
        t = self.say('Tell Launch to ship')['ticket']
        self.names = lambda: {'desk/a': 'Review'}
        self.say('yes', ticket=t, heard=True)
        self.assertNotIn('ticket', self.say('Tell Launch to ship'))
        self.assertIn('ticket', self.say('Tell Review to ship'))
        self.assertFalse(self.sent)

    def test_choice_and_risk(self):
        self.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                      detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])
        t = self.say('What is Colors asking?')['ticket']
        t = self.say('Option two', ticket=t, heard=True)['ticket']
        self.say('yes', ticket=t, heard=True)
        self.assertEqual(self.sent[0]['answers'], [dict(pick=[1])])
        self.q['questions'][0]['options'][1]['description'] = 'Run this command'
        self.assertNotIn('ticket', self.say('What is Colors asking?'))

    def test_job_reply(self):
        self.post = lambda *args, **kw: dict(ok=True, job='test')
        self.job = lambda *args: dict(machine='desk', state='queued')
        t = self.say('Go check on the CI for Atlas')['ticket']
        t = self.say('yes', ticket=t, heard=True)['ticket']
        self.assertTrue(self.say('', ticket=t)['watch'])
        self.job = lambda *args: dict(machine='desk', state='done', sid='new')
        self.rows.append(dict(title='Atlas CI', sid='new', last_ts=100, status='idle'))
        self.assertIn('Tests passed', self.say('', ticket=t)['say'])
        self.assertNotIn('ticket', self.say('', ticket=t))

    def test_computer_names(self):
        self.fleet.snapshot = lambda: dict(machines=[
            dict(name='desk', label='Office Mac', sessions=self.rows),
            dict(name='home', label='Home Mac', sessions=[dict(self.rows[0], sid='other')])])
        self.assertTrue(self.say('Tell Launch to run tests')['listen'])
        r = self.say('Tell Launch on Office Mac to run tests')
        self.assertIn('Office Mac', r['say'])
        self.say('yes', ticket=r['ticket'], heard=True)
        self.assertEqual(self.sent[0]['machine'], 'desk')

    def test_fresh_turn_invalidates_confirmation(self):
        t = self.say('Tell Launch to ship')['ticket']
        self.say('What needs my attention?')
        self.say('yes', ticket=t, heard=True)
        self.assertFalse(self.sent)

    def test_other_window_and_cancel(self):
        t = self.say('Tell Launch to check tests')['ticket']
        result = self.voice.post(dict(session='b'*24, text='yes', ticket=t, heard=True), 'desktop', 'local', 'app')
        self.assertNotIn('ticket', result)
        self.say('no', ticket=t, heard=True)
        self.say('yes', ticket=t, heard=True)
        self.assertFalse(self.sent)

    def test_no_command_or_disguised_tool(self):
        self.assertNotIn('ticket', self.say('Tell Launch to /clear'))
        self.q['tool'] = 'Bash'
        self.assertNotIn('ticket', self.say('Read the question in Colors'))
        self.assertFalse(self.sent)

    def test_route(self):
        import server
        result = server.App.post(self, '/api/voice', dict(session='z'*24, text='Which chats need me?'),
                                 'SwitchboardDesktop', peer='here')
        self.assertIn('Colors', result['say'])
