"""An Antigravity chat only gets a message in agy's mode that asks (#797). Against tests/fake_acp.py, which starts in auto, as Google's
docs say of agy, and goes back to it with every change of model."""
import json, unittest
from unittest import mock
from tests.helpers import until
from tests.test_acp_chats import NO_JOB
from tests.test_agy_model import NO_WIN, ModelBase


class ModeTest(ModelBase):
    def order(self):
        """What agy was sent that matters here, in turn."""
        out = []
        for d in map(json.loads, (self.fake / 'got.txt').read_text().splitlines()):
            if d.get('method') == 'session/set_config_option':
                out.append('{configId}={value}'.format(**d['params']))
            elif d.get('method') in ('session/new', 'session/load', 'session/resume', 'session/prompt'):
                out.append(d['method'][8:])
        return out

    def mode(self):
        return [f.read_text() for f in self.fake.glob('*.mode')]

    def test_before_every_message(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.order(), ['new', 'mode=default', 'prompt', 'mode=default', 'prompt'])
        self.assertEqual(self.lines(sid)[-1], 'text: You wrote: more')

    @NO_WIN
    def test_after_a_change_of_model(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.change(sid, model='gemini-helium', effort='low')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertEqual(self.order()[-4:], ['model=gemini-helium', 'thought_level=low', 'mode=default', 'prompt'])
        self.assertEqual(self.mode(), ['default'])

    def test_after_a_restart(self):
        sid = self.start('hello')
        self.quiet(sid)
        self.ok('stop', sid=sid)
        until(lambda: not self.sb.acp_running(sid), 'it is over')
        for f in self.fake.glob('*.mode'):
            f.write_text('auto')
        self.ok('say', sid=sid, text='more')
        self.quiet(sid)
        self.assertIn(self.order()[-3], ('load', 'resume'))
        self.assertEqual(self.order()[-2:], ['mode=default', 'prompt'])
        self.assertEqual(self.mode(), ['default'])

    def not_sent(self, sid):
        until(lambda: any(x == 'Not sent: hello' for x in self.notes(sid)), 'it says so')
        self.assertEqual(self.texts(), [])
        self.assertIn(self.sb.AGY_UNSURE, self.notes(sid))

    def notes(self, sid):
        return [x.partition(': ')[2] for x in self.lines(sid) if x.startswith('note: ')]

    def test_a_mode_that_does_not_change(self):
        (self.fake / 'mode-stuck').touch()
        self.not_sent(self.start('hello'))

    def test_no_mode_to_read(self):
        (self.fake / 'no-modes').touch()
        self.not_sent(self.start('hello'))

    @NO_JOB
    def test_turned_off_just_before_the_message(self):
        self.here()
        who = self.sb.ACP_AGENTS['antigravity']
        ready = type(who).ready

        def late(who, client, session):
            ready(who, client, session)
            client.set_option(session, 'mode', 'accept-edits')
        with mock.patch.object(type(who), 'ready', late):
            sid = self.start('hello')
            until(lambda: 'Not sent: hello' in self.notes(sid), 'it says so')
            self.quiet(sid)
        self.assertEqual(self.texts(), [])
        self.assertEqual((self.row(sid)['state'], self.row(sid)['needs']), ('blocked', self.sb.ACP_NO_LINES['free']))

    def test_one_that_leaves_the_mode_is_stopped(self):
        for how in ('mode auto', 'mode auto alone', 'mode accept-edits', 'mode something-new'):  # any name we don't know may not ask
            with self.subTest(how):
                sid = self.start(how)
                until(lambda: self.sb.ACP_FREE in self.notes(sid), 'it says so')
                until(lambda: not self.sb.acp_running(sid), 'it is over')
                r = self.row(sid)
                self.assertEqual((r['status'], r['state'], r['needs']), ('idle', 'blocked', self.sb.ACP_NO_LINES['free']))

    def test_plan_only_reads(self):
        for how in ('mode plan', 'mode plan alone'):
            sid = self.start(how)
            self.quiet(sid)
            self.assertNotIn(self.sb.ACP_FREE, self.notes(sid))
            self.ok('say', sid=sid, text='more')
            self.quiet(sid)
            self.assertEqual(self.order()[-2:], ['mode=default', 'prompt'])

    def test_the_app_can_tell(self):
        self.assertIn('agy_asks', self.sb.AGENT_FEATURES)


if __name__ == '__main__':
    unittest.main()
