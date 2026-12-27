"""What the settings that use Claude send is what their words say (server/options.py). Each request is built by the code
that sends it and compared whole. When one changes, a test here fails: name the new thing in the setting's words first,
then add it to the list below."""
import json, sys, time, unittest
from pathlib import Path
from unittest import mock
from tests.helpers import fresh_sb, sb_options, user, assistant, write_transcript
import tests.test_auto as ta
from tests.test_rpc import RpcBase, NOW, SID_A

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import options  # noqa: E402

CARD = {'the last message': "chat's last message", 'the call it waits on': 'command waiting for permission', 'needs': 'what the chat says it needs'}
AUTO = {'name': 'ID', 'label': 'display name', 'os': 'operating system', 'cpu': 'processor', 'ram_gb': 'total and free memory',
        'ram_free_gb': 'total and free memory', 'gpu': 'graphics card', 'tools': 'available tools, connected phones',
        'running_chats': 'number of working chats', 'repos': 'repository folders', 'also': 'capabilities you added'}
COMMAND = ('how long the chat has been idle', 'idle limit', 'ID', 'command line', 'running time', 'processor use', 'open ports',
           'output file names, when they last changed and their last lines')
SCHEDULED = ('current time', 'task text', 'schedule', 'creation time', 'whether the task repeats', 'past runs',
             'when the chat started', 'recent messages', 'tool errors with their times')


def ts(t):
    return time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(t))


class WhatIsSent(RpcBase):
    def named(self, key, phrases):
        sends = next(o[4] for o in options.OPTIONS if o[0] == key)
        for p in phrases:
            self.assertIn(p, sends, key)

    def test_every_setting_that_uses_claude_is_checked_here(self):
        self.assertEqual([o[0] for o in options.OPTIONS if o[1] == 'ai'],
                         ['ai_ask_cards', 'ai_chat_names', 'ai_auto_machine', 'ai_stop_check'])

    def test_a_waiting_chat(self):
        sb_options(self.sb, ai_ask_cards=True)
        said = assistant(ts(NOW - 90), 'Shall I?')
        said['message']['content'] = [{'type': 'text', 'text': 'Shall I?'},
                                      {'type': 'tool_use', 'id': 't', 'name': 'Bash', 'input': {'command': 'make all'}}]
        path = write_transcript(self.cdir / 'projects' / 'p1', [user(ts(NOW - 99), 'an earlier message'), said], name=f'{SID_A}.jsonl')
        self.cdir.joinpath('jobs', 'abcd1234').mkdir(parents=True)
        self.cdir.joinpath('jobs', 'abcd1234', 'state.json').write_text(json.dumps({'needs': 'a yes', 'other': 'not sent'}))
        sent = []
        self.sb.build_ask(path, SID_A, 'abcd1234', runner=lambda text, system: sent.append(text) or '{}')
        call = self.sb._tool_line('Bash', {'command': 'make all'})
        self.assertEqual(sent, [f"Claude's last message:\n<<<\nShall I?\n\n[waiting to run {call}]\n>>>\n\n"
                                'What the session says it needs: a yes\n\nReply with the JSON object only.'])
        self.named('ai_ask_cards', CARD.values())

    def test_a_new_chat(self):
        sent = []
        self.sb.prompt_title('Fix the lights', runner=lambda text: sent.append(text) or 'Fix the lights')
        self.assertEqual(sent, ['<message>\nFix the lights\n</message>'])
        self.named('ai_chat_names', ['first message of a new chat to Claude'])

    def test_a_task_sent_to_auto(self):
        t = ta.AutoServer()
        app, sent = t.make(), []
        cands = [('tower', 'Tower', dict(ta.PC, also=['prints labels']))]
        with mock.patch.object(app, '_call', lambda name, req, timeout=None: sent.append(req['prompt']) or {'text': '{"machine": "tower"}'}):
            app.feat.auto.ask_claude(cands, app.fleet.snapshot(), 'Fix the lights', 'garden-app')
        head, rows, folder, task = sent[0].split('\n', 1)[0], sent[0].split('\n')[1], *sent[0].split('\n\n')[1:]
        self.assertEqual((head, folder, task), ('Machines:', 'Folder the user chose: garden-app', 'Task:\nFix the lights'))
        self.assertEqual(set(json.loads(rows)[0]), set(AUTO))
        self.named('ai_auto_machine', ['your task and the folder you chose', *AUTO.values()])

    def test_a_leftover_command(self):
        sb, now = fresh_sb(self.tmp) if hasattr(self, 'tmp') else self.sb, 1_790_000_000
        procs = {500: {'ppid': 1, 'name': 'claude', 'age': 9000}, 501: {'ppid': 500, 'name': '/bin/zsh', 'age': 7200}}
        with mock.patch.multiple(sb, _cmdlines=lambda pids, loose=None: {501: ['zsh', '-c', 'npm run dev']},
                                 cpu_sample=lambda pids: {501: 0.5}, CPU_SAMPLE=2, _listening=lambda pids: {501: ['*:3000']},
                                 _task_outputs=lambda *a, **k: [('b1.output', 7200, ['ready'])]):
            text = sb.cmd_evidence(SID_A, {'pid': 500, 'id': 'aaaaaaaa'}, procs, now, 86400, now - 90000)[0]
        self.assertEqual(text, 'The chat has been idle for 1 day. The period that counts: 1 day.\n\nProcesses under the chat:\n'
                               '- pid 501 (started by the chat): `zsh -c npm run dev`; running for 2 hours; 50.0% of one core over 2 seconds; '
                               'listening on *:3000\n\nOutput files of its background commands:\n'
                               '- b1.output: last written 2 hours ago\n    ready')
        self.named('ai_stop_check', COMMAND)

    def test_a_scheduled_task(self):
        now = 1_790_000_000
        made, h = now - 7200, 'made {} (2 hours ago)'
        task = {'deleted': False, 'created': made, 'recurring': True, 'max_age': None, 'fires': 1, 'last_fire': now - 3600,
                'cron': '0 9 * * *', 'prompt': 'check the build', 'id': 'aaaa1111'}
        bad = dict(user(ts(now - 3600), ''), message={'role': 'user', 'content': [
            {'type': 'tool_result', 'tool_use_id': 't', 'is_error': True, 'content': 'token expired'}]})
        path = write_transcript(self.cdir / 'projects' / 'p1', [user(ts(now - 7200), 'watch it'), bad, assistant(ts(now - 3600), 'It failed.')],
                                name=f'{SID_A}.jsonl')
        w = self.sb._when
        with mock.patch.object(self.sb, 'sched_tasks', lambda p: [task]):
            text = self.sb.sched_evidence(path, now, born=now - 1800)
        self.assertEqual(text, f'Now: {w(now)}.\n\nScheduled tasks the chat set up and did not delete:\n- schedule `0 9 * * *`; '
                               f'{h.format(w(made))}; recurring; the process the chat runs in now was started {w(now - 1800)}, after the '
                               'task was made; if the chat was restarted since, the task may no longer be in force; 1 runs in the '
                               f'transcript, the last one {w(now - 3600)} (1 hour ago).\n    what it does: check the build\n\n'
                               'Its last messages, oldest first:\n- prompt, 2 hours ago: watch it\n- Claude, 1 hour ago: It failed.\n\n'
                               'Errors in its recent tool calls:\n- 1 hour ago: token expired')
        self.named('ai_stop_check', SCHEDULED)


if __name__ == '__main__':
    unittest.main()
