"""Every chat setting in the apps: fast mode and the output style (Switchboard's own names, passed to Claude Code as
one --settings value), the saved agents and styles the pickers list, and forking a chat."""
import json
import sys
import time
import unittest
from pathlib import Path

from tests.test_rpc import RpcBase, NOW
from tests.test_v2_live import ServerBase, sid, live

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import flags as flags_mod  # noqa: E402
import server  # noqa: E402


class SettingsFlagsServerTest(unittest.TestCase):
    def test_parse_takes_fast_mode_and_a_style(self):
        r = flags_mod.parse([['--fast-mode'], ['--output-style', 'Concise']])
        self.assertEqual(r['flags'], [['--fast-mode'], ['--output-style', 'Concise']])
        self.assertTrue(flags_mod.settings_in(r['flags']))
        self.assertFalse(flags_mod.settings_in([['--brief']]))
        for bad in ([['--fast-mode', 'yes']], [['--output-style', 'two words']], [['--output-style', '../x']],
                    [['--output-style', '{"x":1}']]):
            with self.subTest(bad=bad), self.assertRaises(flags_mod.FlagError):
                flags_mod.parse(bad)

    def running(self, flags=(), **now):
        return {'kind': 'background', 'status': 'idle', 'now': dict({'model': 'opus'}, **now),
                'launch': {'flags': [list(f) for f in flags], 'from': 'roster'}}

    def test_fast_mode_shows_from_the_replies_and_turns_off_live(self):
        s = self.running(fast=True)
        v = flags_mod.view(s)
        self.assertIn('--fast-mode', [x['name'] for x in v['active']])
        p = flags_mod.plan(s, {'flags': []})
        self.assertEqual((p['cmds'], p['relaunch']), (['/fast off'], False))
        p = flags_mod.plan(self.running(), {'flags': [['--fast-mode']]})
        self.assertEqual((p['cmds'], p['relaunch']), (['/fast on'], False))

    def test_a_started_fast_chat_is_listed_once(self):
        v = flags_mod.view(self.running([['--fast-mode']], fast=True))
        self.assertEqual([x['name'] for x in v['active']].count('--fast-mode'), 1)

    def test_another_style_is_typed_in_once(self):
        s = self.running([['--output-style', 'Concise']])
        p = flags_mod.plan(s, {'flags': [['--output-style', 'Learning']]})
        self.assertEqual((p['cmds'], p['relaunch']), (['/output-style Learning'], False))
        p = flags_mod.plan(s, {'flags': []})
        self.assertEqual(p['cmds'], ['/output-style default'])

    def test_with_a_relaunch_they_ride_along_as_flags(self):
        p = flags_mod.plan(self.running(), {'flags': [['--fast-mode'], ['--agent', 'reviewer']]})
        self.assertTrue(p['relaunch'])
        self.assertEqual(p['cmds'], [])
        self.assertIn(['--fast-mode'], p['body']['flags'])


class SettingsFlagsAgentTest(RpcBase):
    def test_they_go_in_as_one_settings_value(self):
        known = {'--settings', '--chrome'}
        got = self.sb.check_flags([['--fast-mode'], ['--output-style', 'Concise']], self.root, known=known)
        self.assertEqual(got, ['--fast-mode', '--output-style=Concise'])
        with self.assertRaises(ValueError):  # a Claude Code with no --settings cannot take them
            self.sb.check_flags([['--fast-mode']], self.root, known={'--chrome'})
        argv = self.sb.launch_argv({'flags': got + ['--brief'], 'prompt': 'go'}, exe='claude')
        i = argv.index('--settings')
        self.assertEqual(json.loads(argv[i + 1]), {'fastMode': True, 'outputStyle': 'Concise', 'permissions': {'allow': [self.sb.TODO_ALLOW]}, 'env': {self.sb.TODO_ENV: '1'}})
        self.assertNotIn('--fast-mode', argv)
        self.assertEqual(argv[-2:], ['--brief', 'go'])

    def test_read_back_off_the_command_line(self):
        fl, other = self.sb.flag_list(['claude', '--bg', '--settings', '{"fastMode":true,"outputStyle":"Learning"}', '--brief'])
        self.assertEqual(fl, [['--fast-mode'], ['--output-style', 'Learning'], ['--brief']])
        self.assertEqual(other, [])
        fl, _ = self.sb.flag_list(['claude', '--settings', '{"outputStyle":"a b; rm","apiKeyHelper":"x"}'])
        self.assertEqual(fl, [], 'only our own keys, and only values the check takes')
        fl, _ = self.sb.flag_list(['claude', '--settings', 'my-settings.json'])
        self.assertEqual(fl, [])

    def test_fork_keeps_the_original(self):
        argv = self.sb.launch_argv({'resume': 'abc', 'fork': True}, exe='claude')
        self.assertEqual(argv[-2:], ['abc', '--fork-session'])
        self.assertNotIn('--fork-session', self.sb.launch_argv({'resume': 'abc'}, exe='claude'))
        self.assertIn('fork', self.sb.AGENT_FEATURES)
        self.assertIn('settings_flags', self.sb.AGENT_FEATURES)

    def test_saved_agents_and_styles_are_listed_by_name(self):
        home = self.sb.claude_dir()
        (home / 'agents').mkdir(parents=True, exist_ok=True)
        (home / 'agents' / 'reviewer.md').write_text('---\nname: reviewer\ndescription: Reviews a diff\n---\nSecret body')
        (home / 'agents' / 'spaced.md').write_text('---\nname: two words\n---\n')
        (home / 'output-styles').mkdir(parents=True, exist_ok=True)
        (home / 'output-styles' / 'terse.md').write_text('Just the body')
        got = self.sb.agents_and_styles()
        self.assertEqual(got['agents'], [{'name': 'reviewer', 'description': 'Reviews a diff'}])
        self.assertEqual(got['styles'], [{'name': 'terse', 'description': ''}])
        self.assertNotIn('Secret', json.dumps(got))


class SettingsFlagsHttpTest(ServerBase):
    def wait(self, verb):
        for _ in range(50):
            got = [r for n, r in self.f.calls if r['verb'] == verb]
            if got:
                return got
            time.sleep(0.05)
        return []

    def test_an_older_agent_is_told_to_update(self):
        self.app.fleet.poll()
        with self.assertRaises(server.HttpError) as cm:
            self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'flags': [['--fast-mode']]})
        self.assertEqual(cm.exception.code, 409)
        self.f.features['desk'].append('settings_flags')
        self.app.fleet.poll()
        r = self.app.post('/api/new', {'machine': 'desk', 'folder': 'p', 'name': 'Try it', 'computer': True,
                                       'flags': [['--fast-mode'], ['--output-style', 'Concise'], ['--worktree', 'feat-a'],
                                                 ['--agent', 'reviewer']]})
        self.assertTrue(r['ok'])
        req = self.wait('start')[0]
        self.assertEqual((req['name'], req['computer']), ('Try it', True))
        self.assertIn(['--output-style', 'Concise'], req['flags'])

    def test_fork_goes_to_the_machine_as_a_resume(self):
        self.f.sessions['desk'] = [live(1)]
        self.app.fleet.poll()
        with self.assertRaises(server.HttpError) as cm:
            self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1), 'fork': True})
        self.assertEqual(cm.exception.code, 409)
        self.f.features['desk'].append('fork')
        self.app.fleet.poll()
        r = self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1), 'fork': True})
        self.assertTrue(r['ok'])
        self.assertTrue(self.wait('resume')[0].get('fork'))

    def test_a_codex_fork_needs_an_agent_that_forks_codex(self):
        self.f.features['desk'].append('fork')
        self.f.sessions['desk'] = [dict(live(1), agent='codex')]
        self.app.fleet.poll()
        with self.assertRaises(server.HttpError) as cm:
            self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1), 'fork': True})
        self.assertEqual(cm.exception.code, 409)
        self.assertIn('Codex', str(cm.exception))
        self.f.features['desk'].append('codex_fork')
        self.app.fleet.poll()
        r = self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1), 'fork': True})
        self.assertTrue(r['ok'])
        self.assertTrue(self.wait('resume')[0].get('fork'))

    def test_a_fork_is_its_own_job_next_to_a_resume(self):
        self.f.features['desk'].append('fork')
        self.f.sessions['desk'] = [live(1)]
        self.app.fleet.poll()
        a = self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1)})
        b = self.app.post('/api/action', {'machine': 'desk', 'verb': 'resume', 'sid': sid(1), 'fork': True})
        self.assertNotEqual(a.get('job'), b.get('job'), 'a fork never folds into a resume on its way')


if __name__ == '__main__':
    unittest.main()
