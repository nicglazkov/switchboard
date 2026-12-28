"""Board speech samples. Each heading names the expected first response."""
import unittest
from types import SimpleNamespace

from tests import test_voice


TABLE = """
[running]
What is running?
What's running?
What's going on?
Hey, what's going on?
What is happening?
Um, which chats are working?
Could you tell me what's running?
Who's busy?
Which chats are busy?
What's still running?
What are my chats doing?
Anything running?
So, what's working?
Who's working?
What's happening right now?
What's going on with my chats?
Please tell me what's running.
Uh, who is working?
What's active?
What's running right now?
[needs]
What needs me?
Who needs me?
What needs my attention?
Which chats need me?
Anything waiting for me?
Who's waiting on me?
Does anyone need me?
Are there any questions?
What needs an answer?
Who's waiting for me?
Any chats waiting for me?
Please, what needs me?
Um, what needs my attention?
Can you tell me who needs me?
Is anything waiting on me?
[finished]
What finished?
What's finished?
What's done?
What just finished?
Which chats finished?
Which chats are done?
Did anything finish?
What has finished?
Who's done?
What got done?
Hey, what's done?
What is finished?
Which chats have finished?
Anything finished?
What's completed?
[read]
Read the last answer from Launch.
Read me the last answer of Launch.
What did Launch say?
What did Launch just say?
Read out the last reply in Launch.
Read Launch's last answer.
What's the last reply from Launch?
Read me Launch’s last message.
Can you read the latest answer from Launch?
Tell me what Launch said.
What was the last answer in Launch?
Read the last response from Launch.
Read the latest reply from Launch.
What did Launch answer?
Read the answer in Launch.
Please read me the last reply from Launch.
What was Launch's last reply?
Read me the answer from Launch.
What did the Launch chat say?
Read Launch’s reply.
[stop]
Stop Launch.
Please stop Launch.
Can you stop Launch?
Stop the Launch chat.
Stop work in Launch.
Tell Launch to stop.
Ask Launch to stop working.
Stop working on Launch.
Cancel work in Launch.
Stop the chat called Launch.
[open]
Open Launch.
Talk to Launch.
Switch to Launch.
Open chat Launch.
Please open Launch.
Could you open Launch?
Take me to Launch.
Open the Launch chat.
Let me talk to Launch.
Hey, switch to Launch.
[send]
Tell Launch to run tests.
Ask Launch to check the price.
Message Launch that the build passed.
Send to Launch saying try again.
Could you ask Launch to run lint?
Please tell Launch to try blue.
Um, ask Launch to try red.
Hey, tell Launch to use 32 threads.
Ask Launch if the build passed.
Ask Launch how much it costs.
Ask Launch whether we're ready.
Ask Launch when it finishes.
Tell Launch to test on January 5.
Tell Launch to check at 11:45 tomorrow.
Ask Launch to compare 1.2 and 1.3.
Ask Launch to check the logs and run the tests.
Tell Launch that I changed my mind.
Tell Launch to stop using green.
Tell Launch to set it to 15, no, 50.
Tell Launch to add two tests, actually three tests.
[correct]
Tell Colors, sorry, Launch to check the build.
Ask Colors, I mean Launch, to run lint.
Tell Colors no I mean Launch to fix that.
Tell, uh, tell Launch to try red.
Ask, ask Launch to test it.
Tell Launch, sorry, tell Launch to try again.
Tell Colors, actually Launch, to redo it.
Ask Colors, no, Launch to check the date.
Tell Launch to, uh, compare both.
Well, could you tell Launch to retry?
[near]
Ask Lunch to fix the build.
Tell Launsh to check the logs.
Tell Launchh to run lint.
Ask Lanch to try again.
Message Launche that it's ready.
Tell Lawnch to rebuild.
Ask Laun to test the patch.
Tell Launck to retry.
Tell Launc to check the price.
Ask Laaunch to check that.
[ambiguous]
Tell Map to check lint.
Ask Map to check costs.
Tell Map to retry.
Ask Map to compare both.
Message Map that it worked.
[unknown]
Ask Neptune to test.
Tell Missing to go ahead.
Ask Green to fix it.
Tell the other one to check.
Message Tuesday that it worked.
[new]
Start a chat about the tides.
Start another chat about the moon.
Start a new chat about the price.
Could you start a chat about home repairs?
Open a new chat about gardening.
New chat about autumn.
Create a chat about taxes.
Start a chat about testing in Launch.
Please start a chat about hiking.
Can you start a new chat about Python?
[agent]
Start a chat with Codex about lunch.
Start a Codex chat about testing.
Start a new chat using Codex to write a test.
Start a chat with Codex to inspect this.
Open a Codex chat about apps.
Start a chat using Codex about the build.
New Codex chat about March 20.
Start a new Codex chat to check pricing.
Please start a Codex chat about the board.
Start a chat with Codex about version 4.
[machine]
Start a chat on Laptop about the tests.
Start a new chat on the Laptop to check prices.
Start a chat on Laptop to run tests.
Start a chat on my Laptop about Paris.
New chat on Laptop about books.
Start a chat on Laptop about May 3.
Start another chat on Laptop about the move.
Start a chat on the Laptop about food.
Please start a chat on Laptop to check files.
Create a chat on Laptop about the app.
[project]
Go check on the CI for Atlas.
Check the build for Atlas.
Please check C I in Atlas.
Start work on Atlas to fix the tests.
Start a chat in Atlas to run lint.
Check tests on Atlas.
Could you check CI for Atlas?
Check the tests in Atlas.
Start a chat in project Atlas about tests.
Start work in Atlas to run the checks.
[combo]
Start a Codex chat in Atlas on Laptop to run lint.
Start a chat with Codex on Laptop in Atlas about the build.
Start a chat on Laptop with Codex in Atlas to test.
Start a new chat in Atlas with Codex on Laptop about release 2.
Open a Codex chat on Laptop in Atlas about prices.
[change]
Never mind.
Forget it.
Forget that.
Cancel.
I changed my mind.
Scratch that.
Nevermind!
Um, never mind.
No, forget it.
Actually, never mind.
[hello]
Hi.
Hello!
Hey there.
Good morning.
Hi there.
Are you there?
Can you hear me?
Thanks.
Thank you.
How are you?
[noise]
<silence>
Um.
Uh...
Er.
Hmm.
So.
Well.
Um, uh.
Like...
Ah.
[tap]
Read the question in Colors.
What is Colors asking?
Answer Colors with deny.
Read me the request in Colors.
Read out the question from Colors.
[two]
Tell Launch to run lint and tell Max to run tests.
Ask Launch to check it then ask Max to retry.
Tell Launch to start and stop Max.
Stop Launch and open Max.
Open Launch and then tell Max to wait.
[dictation]
Explain why the sky is blue.
Can you help me plan for June 18?
Tell me to stop talking about it.
I need two things, first check prices and then list alternatives.
Please compare 4.5 and 4.05 without rounding.
What is a running average?
I was going to ask about the budget, but actually check the photos first.
Tell me what a compiler does.
Remind me what we said about the deadline on Friday.
I want to start a chat application from scratch.
"""


def cases():
    for line in TABLE.strip().splitlines():
        if line.startswith('['):
            group = line[1:-1]
        else:
            yield group, '' if line == '<silence>' else line
    for topic in ('travel', 'tests', 'pricing', 'photos', 'schedules'):
        yield 'long', (f'Please start a chat about {topic}. ' +
                       'I need the full comparison, including the first two options we considered last week. ' * 8 +
                       'Actually make that three options, and send me the result by May 15.')


def setup():
    c = test_voice.Conversation()
    c.setUp()
    c.rows[0].update(status='busy')
    c.rows += [dict(title='Max', sid='x', status='idle'), dict(title='Mat', sid='m', status='idle'),
               dict(title='Garden', sid='g', status='done')]
    c.fleet.snapshot = lambda: dict(machines=[dict(name='desk', online=True, sessions=c.rows),
                                              dict(name='laptop', label='Laptop', online=True, sessions=[])])
    c.projects[0]['copies'].append(dict(machine='laptop', folder='atlas'))
    c.feat.auto = SimpleNamespace(route=lambda text, **kw: dict(machine='desk', folder=kw.get('folder', '')))
    c.interrupt = c.message
    return c


def matches(group, text, c, r):
    line = r['say'].lower()
    choices = [v['say'].lower() for v in r.get('choices') or []]
    if c.sent or 'could not confirm' in line:
        return False
    expect = dict(running='launch', needs='colors', finished='garden', read='tests passed', tap='tap',
                  hello='help', noise='what would', two='one at a time')
    if group in expect:
        return expect[group] in line and not r.get('ticket')
    if group == 'change':
        return not r.get('ticket') and any(x in line for x in ('cancel', 'nothing pending'))
    if group in ('near', 'ambiguous', 'unknown'):
        want = dict(near=['launch'], ambiguous=['max', 'mat'], unknown=['new chat'])[group]
        return 'yes' not in choices and 'cancel' in choices and all(any(x in v for v in choices) for x in want)
    if not r.get('confirm') or 'yes' not in choices:
        return False
    a = c.voice.tickets[r['ticket']][2]
    if group in ('send', 'correct', 'open', 'stop'):
        return a.get('chat', (None, None))[1] == 'a' and dict(
            send='send', correct='send', open='talk', stop='stop')[group] in line
    if group == 'project':
        return 'project' in a and 'atlas' in line
    if group == 'combo':
        return all(w in line for w in ('atlas', 'codex', 'laptop'))
    return ('new' in a and ('codex' in line if group == 'agent' else 'laptop' in line if group == 'machine'
            else a['text'] == text if group == 'dictation' else a['text'] == text.split('about ', 1)[1]))


def verdict(group, text, c, r):
    if matches(group, text, c, r):
        return 'pass'
    if c.sent:
        return 'wrong guess'
    if group in ('hello', 'noise') or (group == 'change' and not r.get('ticket')):
        return 'mechanical reply'
    if r.get('confirm') and any(x['say'] == 'yes' for x in r.get('choices', [])):
        return 'needless question' if group in ('running', 'needs', 'finished', 'hello', 'noise', 'change', 'read') else 'wrong guess'
    if r.get('choices') and group not in ('near', 'ambiguous', 'unknown'):
        return 'needless question'
    return 'dead end'


class BoardWords(unittest.TestCase):
    def test_first_turn(self):
        samples = list(cases())
        self.assertGreaterEqual(len(set(t for _, t in samples)), 200)
        for group, text in samples:
            with self.subTest(group=group, text=text):
                c = setup()
                r = c.board(text)
                self.assertEqual(verdict(group, text, c, r), 'pass', r)

    def test_only_a_heard_yes_can_stop_the_same_busy_chat_once(self):
        c = setup()
        for change in (dict(sid='replacement'), dict(title='Elsewhere'), dict(status='waiting'), dict(asks=1)):
            old = c.rows[0].copy()
            ticket = c.board('Stop Launch')['ticket']
            c.rows[0].update(change)
            c.board('yes', ticket)
            c.rows[0] = old
        ticket = c.board('Stop Lunch')['ticket']
        ticket = c.board('yes', ticket)['ticket']
        ticket = c.board('Launch', ticket)['ticket']
        ticket = c.board('yes', ticket, heard=False)['ticket']
        ticket = c.board('yes, but wait', ticket)['ticket']
        self.assertFalse(c.sent)
        c.board('yes', ticket)
        c.board('yes', ticket)
        self.assertEqual(c.sent, [dict(machine='desk', sid='a', when='voice')])

    def test_status_does_not_edit_a_message(self):
        c = setup()
        ticket = c.board('Tell Launch to add 2, actually 3.')['ticket']
        for words, expected in [('Um, what finished?', 'Garden'), ('Who needs me?', 'Colors')]:
            r = c.board(words, ticket)
            self.assertIn(expected, r['say'])
            ticket = r['ticket']
        c.board('yes', ticket)
        self.assertEqual(c.sent[0]['text'], 'add 2, actually 3.')

    def test_project_and_agent_survive_selection(self):
        c = setup()
        choice = c.board('Start a Codex chat in Atla to check prices.')
        proposal = c.board('Atlas on laptop', choice['ticket'])
        self.assertFalse(c.sent)
        c.board('yes', proposal['ticket'])
        self.assertEqual(c.sent, [dict(machine='laptop', folder='atlas', agent='codex',
                                      prompt='check prices.' + test_voice.SPOKEN)])

    def test_never_read_another_chat_or_private_text(self):
        c = setup()
        ticket = c.board('What did Lunch say?')['ticket']
        c.rows[0]['sid'] = 'changed'
        self.assertNotIn('Tests passed', c.board('Launch', ticket)['say'])
        c.get = lambda path: dict(items=[dict(k='text', text='Confidential. Hidden.'), dict(k='user', text='Hidden.')])
        self.assertNotIn('Hidden', c.board('Read the answer from Launch')['say'])

    def test_harmless_question_requires_a_choice_then_confirmation(self):
        c = setup()
        c.q.update(kind='question', title='Claude has a question', line='Which theme?', choices=['answer'],
                   detail=[], questions=[dict(question='Which theme?', options=[dict(label='Light'), dict(label='Dark')])])
        for locked in (True, False):
            prompt = c.say('Read the question in Colors', op='board', tap_only=False)
            self.assertIn('Which theme?', prompt['say'])
            choice = c.say('option two', op='board', ticket=prompt['ticket'], heard=True, tap_only=False)
            self.assertIn('Dark', choice['say'])
            self.assertFalse(c.sent)
            c.say('yes', op='board', ticket=choice['ticket'], heard=True, tap_only=locked)
        self.assertEqual(c.sent, [dict(machine='desk', sid='b', id='q', choice='answer', answers=[dict(pick=[1])])])

    def test_unknown_settings_preserve_the_request(self):
        c = setup()
        pick = c.board('Start a chat with Coda on Notebook to run lint.')
        self.assertIn('agent', pick['say'])
        pick = c.board('Codex', pick['ticket'])
        self.assertIn('computer', pick['say'])
        offer = c.board('Laptop', pick['ticket'])
        self.assertFalse(c.sent)
        c.board('yes', offer['ticket'])
        self.assertEqual(c.sent, [dict(machine='laptop', folder='', agent='codex',
                                      prompt='run lint.' + test_voice.SPOKEN)])

    def test_change_of_mind_retires_the_proposal(self):
        c = setup()
        for word in ('I changed my mind', 'Uh, scratch that', 'No, forget it'):
            offer = c.board('Tell Launch to run tests')
            self.assertNotIn('ticket', c.board(word, offer['ticket']))
            c.board('yes', offer['ticket'])
        self.assertFalse(c.sent)
