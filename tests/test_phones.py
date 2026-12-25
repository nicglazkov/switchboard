"""#160: a phone taken off the list of paired devices gets nothing more. Every push goes to a stand-in for Apple, and
the node is the stand-in from test_keys."""
import json, sys, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, nodes, phones, server  # noqa: E402
from tests.test_keys import FakeControl  # noqa: E402

PHONE, OTHER, GONE = 'aa' * 32, 'bb' * 32, 'cc' * 32  # device ids
JOB = 's-0123456789ab'


def tok(n):
    return f'{n:02x}' * 32


class FakeApple:
    sandbox = True

    def __init__(self):
        self.sent = []

    def push(self, token, title, body, url, **kw):
        self.sent.append(('alert', token))
        return 200, ''

    def push_widgets(self, token, sandbox=None):
        self.sent.append(('widgets', token))
        return 200, ''

    def push_activity(self, token, state, **kw):
        self.sent.append(('live', token))
        return 200, ''


class RemovedPhoneTest(unittest.TestCase):
    def setUp(self):
        self.control = FakeControl()
        self.addCleanup(self.control.close)
        for d in (PHONE, OTHER):
            self.control.devices.append({'id': d, 'name': 'iPhone of ' + d[:2], 'kind': 'phone', 'paired': 1, 'via': 'code'})
        p = mock.patch.object(nodes, 'CONTROL', self.control.url)
        p.start()
        self.addCleanup(p.stop)
        self.state = Path(mkdtemp())
        self.app = server.App(fleet.Fleet([], lambda *a: {'ok': True}), state_dir=self.state, web_dir=Path(mkdtemp()),
                              cfg_dir=Path(mkdtemp()), poll_every=0)
        self.apple = FakeApple()
        self.push = server.Pushers(self.apple, sleep=lambda s: None)
        self.push.attach(self.app)

    def register(self, dev, n):
        self.app.post('/api/devices', {'token': tok(n), 'name': 'iPhone', 'device': dev})
        self.app.post('/api/widget-token', {'token': tok(n + 1), 'name': 'iPhone', 'device': dev})

    def live(self, dev, n):
        with self.app.jobs_lock:
            self.app.jobs[JOB] = {'state': 'queued', 'step': 'sent', 'kind': 'start', 'machine': 'studio'}
        self.app.live_pusher = None  # the catching-up push is not what is tested
        self.app.post('/api/live', {'job': JOB, 'token': tok(n), 'device': dev})
        self.app.live_pusher = self.push.live

    def everything(self):
        self.apple.sent.clear()
        self.push.alert('t', 'b', '/')
        self.push.widgets()
        if JOB in self.app.jobs:
            self.app._live(JOB)
        return sorted(self.apple.sent)

    def test_a_removed_phone_is_sent_nothing(self):
        self.register(PHONE, 1)
        self.register(OTHER, 3)
        self.live(PHONE, 5)
        self.assertEqual(self.everything(), [('alert', tok(1)), ('alert', tok(3)), ('live', tok(5)), ('widgets', tok(2)), ('widgets', tok(4))])
        self.assertEqual(self.app.post('/api/keys/devices', {'remove': PHONE}), {'ok': True})
        self.assertEqual(self.everything(), [('alert', tok(3)), ('widgets', tok(4))], 'only the phone that is still paired')
        for f in self.state.iterdir():
            if f.is_file():
                for n in (1, 2, 5):
                    self.assertNotIn(tok(n), f.read_text(), f.name)

    def test_a_phone_removed_on_the_command_line_is_sent_nothing_either(self):
        self.register(PHONE, 1)
        self.live(PHONE, 5)
        self.control.devices = [d for d in self.control.devices if d['id'] != PHONE]
        self.assertEqual(self.everything(), [])
        self.assertEqual((self.app.devices(), self.app.widget_tokens()), ({}, {}))

    def test_a_node_that_does_not_answer_costs_nobody_their_notifications(self):
        self.register(PHONE, 1)
        self.control.fail = (500, {'error': 'busy'})
        self.assertEqual(self.everything(), [('alert', tok(1)), ('widgets', tok(2))])

    def test_a_list_that_could_not_be_read_costs_nobody_their_notifications(self):
        self.register(PHONE, 1)
        self.register(OTHER, 3)
        self.live(PHONE, 5)
        everyone = self.everything()
        self.assertEqual(len(everyone), 5)
        paired = self.control.devices
        for fail, devices in ((None, []),  # a node from before this was fixed says the list is empty
                              (None, [{'name': 'no id'}]),
                              ((409, {'ok': False, 'error': "The list of paired devices can't be read."}), paired)):
            self.control.fail, self.control.devices = fail, devices
            self.app.phones._silent = float('-inf')
            self.assertEqual(self.everything(), everyone)
            self.assertEqual({d['known'] for d in self.app.get('/api/push/devices')['devices']}, {None})
        self.control.fail, self.control.devices = None, paired
        self.app.phones._silent = float('-inf')
        self.assertEqual(self.everything(), everyone)
        self.assertEqual(self.app._load_json(phones.REMOVED), {}, 'nobody is remembered as removed')

    def test_removing_the_last_phone_stops_its_notifications(self):
        self.control.devices = [d for d in self.control.devices if d['id'] == PHONE]
        self.register(PHONE, 1)
        self.app.post('/api/keys/devices', {'remove': PHONE})
        self.assertEqual((self.control.devices, self.everything()), ([], []))

    def test_a_phone_that_registered_while_the_node_was_down_is_known_later(self):
        self.control.fail = (500, {'error': 'busy'})
        self.register(PHONE, 1)
        self.control.fail = None
        self.assertEqual(len(self.everything()), 2)
        self.control.devices = [d for d in self.control.devices if d['id'] != PHONE]
        self.assertEqual(self.everything(), [])

    def test_a_removed_phone_cannot_register_again_until_it_is_paired_again(self):
        self.register(PHONE, 1)
        row = next(d for d in self.control.devices if d['id'] == PHONE)
        self.app.post('/api/keys/devices', {'remove': PHONE})
        for body in ({'token': tok(1)}, {'token': tok(1), 'device': PHONE}, {'token': tok(9), 'device': PHONE}):
            for path in ('/api/devices', '/api/widget-token'):
                with self.assertRaises(server.HttpError) as e:
                    self.app.post(path, body)
                self.assertEqual(e.exception.code, 403)
        self.assertEqual(self.everything(), [])
        self.control.devices.append(row)
        self.register(PHONE, 1)
        self.assertEqual(self.everything(), [('alert', tok(1)), ('widgets', tok(2))])
        self.app.post('/api/devices', {'token': tok(1)})  # the app's older version: the token stays this phone's
        self.assertEqual(self.app.devices()[tok(1)]['device'], PHONE)

    def test_a_phone_removed_while_a_push_goes_round_is_skipped(self):
        self.register(PHONE, 1)
        self.register(OTHER, 3)
        real = self.apple.push

        def push(token, *a, **kw):
            self.app.phones.forget([OTHER])
            return real(token, *a, **kw)
        self.apple.push = push
        self.push.alert('t', 'b', '/')
        self.assertEqual(self.apple.sent, [('alert', tok(1))])

    def test_old_tokens_with_no_device_are_listed_and_can_be_removed(self):
        self.app.post('/api/devices', {'token': tok(7), 'name': 'Old iPhone'})
        self.register(PHONE, 1)
        self.app.post('/api/devices', {'token': tok(9), 'name': 'iPhone', 'device': GONE})  # paired with another home
        r = self.app.get('/api/push/devices')
        self.assertNotIn(tok(7), json.dumps(r), 'the token itself is never shown')
        got = {(d['kind'], d['name'], d['known']) for d in r['devices']}
        self.assertEqual(got, {('alerts', 'Old iPhone', False), ('alerts', 'iPhone', False), ('alerts', 'iPhone of aa', True),
                               ('widgets', 'iPhone of aa', True)})
        old = next(d['id'] for d in r['devices'] if d['name'] == 'Old iPhone')
        self.assertEqual(self.app.post('/api/push/devices', {'remove': old}), {'ok': True})
        self.assertNotIn(('alert', tok(7)), self.everything())
        for bad, code in ((old, 404), (None, 400), (5, 400)):
            with self.assertRaises(server.HttpError) as e:
                self.app.post('/api/push/devices', {'remove': bad})
            self.assertEqual(e.exception.code, code)
        self.control.fail = (500, {'error': 'busy'})
        known = {d['name']: d['known'] for d in self.app.get('/api/push/devices')['devices'] if d['device'] == PHONE}
        self.assertEqual(known, {'iPhone': None}, 'nobody can say')

    def test_a_device_id_is_checked(self):
        for bad in (5, '', '../x', ['a' * 64], 'x' * 200):
            with self.assertRaises(server.HttpError) as e:
                self.app.post('/api/devices', {'token': tok(1), 'device': bad})
            self.assertEqual(e.exception.code, 400, bad)


if __name__ == '__main__':
    unittest.main()
