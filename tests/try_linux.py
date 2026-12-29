"""Extra paths for the isolated Linux supervisor. Never use a real home."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import unittest

from tests import test_ideas_44 as watches, test_sleep as sleep

ROOT = Path(__file__).resolve().parents[1]


class LateWatch(watches.WatchTest):
    def test_failed_fix_survives_access_loss_and_replay(self):
        self.act('fix', event=self.token)
        self.app.jobs['j'] = dict(state='error')
        self.service.watch_view(self.local, 'node', self.body['sid'])
        self.app.jobs.clear()
        for access in ('limit', 'denied', 'ok'):
            self.service._ask.return_value = dict(gh=access, pr=self.pr, watch=self.batch)
            with self.assertRaises(watches.Refused):
                self.service.watch_action(dict(self.body, watch_action='fix', event=self.token), 'phone', None)
            view = self.service.watch_view(self.local, 'node', self.body['sid'])
            event, = [row for row in view['watch_events'] if row['id'] == self.token]
            self.assertEqual(event['destination'], self.body['sid'])
            self.assertIn('failed', event['result'])
            self.assertFalse(event['preview'])
        self.app.message.assert_called_once()

    def test_stop_during_scan(self):
        pushes = self.app._push.call_count

        def stop_elsewhere(*args, **kwargs):
            self.service.watch_action(dict(self.body, watch_action='stop'), 'phone', None)
            return dict(pr=self.pr, gh='ok', watch=dict(self.batch, events=['check-9']))

        self.service._ask.side_effect = stop_elsewhere
        with self.assertRaises(watches.Refused):
            self.service._scan_watch(self.url, self.watch)
        self.assertFalse(self.service.watches)
        self.assertEqual(self.app._push.call_count, pushes)
        with self.assertRaises(watches.Refused):
            self.act('fix', event=self.token)
        self.app.message.assert_not_called()


class Linux(unittest.TestCase):
    def test_mixed_review(self):
        import master_checks
        job = dict(final=dict(status='passed'), workers={
            'a': dict(id='a', check=dict(status='passed')),
            'b': dict(id='b', check=dict(status='failed')),
            'c': dict(id='c'),
        })
        summary = master_checks.summary(job)
        self.assertEqual(summary['checked'], ['a'])
        self.assertEqual(summary['failed'], ['b'])
        self.assertEqual(summary['not checked'], ['c'])
        self.assertEqual(master_checks.final_report(job)['needs_person'], ['b', 'c'])

    def test_debs(self):
        import runpy
        runner = runpy.run_path(str(ROOT / 'scripts/checks/tries/run.py'))
        status, detail = runner['packages']()
        self.assertEqual(status, 'PASS', detail)
        for arch in ('AMD64', 'ARM64'):
            package = os.environ['SB_DEB_' + arch]
            dest = Path.cwd() / arch
            subprocess.run(['/usr/bin/dpkg-deb', '-x', package, str(dest)], check=True, timeout=15)
            launcher = dest / 'usr/bin/switchboard-app'
            self.assertEqual(launcher.resolve(), dest / 'usr/lib/switchboard/Switchboard')
            self.assertTrue(os.access(launcher, os.X_OK))
            entry = (dest / 'usr/share/applications/switchboard.desktop').read_text()
            self.assertIn('Exec=switchboard-app', entry)

    def test_decline(self):
        folder = Path(os.environ['SB_TRIES_HOME']) / 'node'
        folder.mkdir()
        kept = folder / 'device.key.kept'
        kept.write_bytes(bytes(range(32)))
        result = subprocess.run([os.environ['SB_NODE_BIN'], 'home', 'move', '--take-back'],
                                input='no\n', text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                env=dict(os.environ, SWITCHBOARD_NODE_CONFIG=str(folder / 'node.json')), timeout=8)
        self.assertEqual(result.returncode, 1)
        self.assertIn('must NEVER run', result.stdout)
        self.assertIn('Type yes', result.stdout)
        self.assertIn('Nothing was changed', result.stdout)
        self.assertEqual(kept.read_bytes(), bytes(range(32)))
        self.assertFalse((folder / 'device.key').exists())
        self.assertFalse((folder / 'node.json').exists())

    def test_index(self):
        result = subprocess.run([sys.executable, '-I', '-B', str(ROOT / 'scripts/lab/search-scale.py')],
                                text=True, stdout=subprocess.PIPE, check=True, timeout=45)
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual([(r['query'], r['run']) for r in rows],
                         [(q, n) for q in ('common', 'rare', 'absent') for n in (1, 2)])
        for r in rows:
            self.assertEqual(r['chats'], 10000)
            self.assertTrue(r['subsecond'])
            print('MEASURE', r['query'], r['run'], r['ms'], flush=True)

    def test_stages(self):
        out = subprocess.check_output([sys.executable, '-I', '-B', str(ROOT / 'scripts/backend_speed.py'),
                                       '--rounds', '10'], text=True, timeout=40)
        rows = [json.loads(line) for line in out.splitlines()]
        self.assertEqual([(r['computers'], r['chats_each']) for r in rows], [(1, 20), (10, 100), (50, 100)])
        for row in rows:
            self.assertCountEqual([r['stage'] for r in row['results']],
                                  ['poll.decode', 'poll.clean', 'list.snapshot', 'list.encode',
                                   'within_snapshot.derive', 'write.100_jobs'])
            for result in row['results']:
                print('MEASURE', result['stage'], row['computers'], result['p95_ms'], flush=True)


class Twenty(sleep.SleepTest):
    def test_idle_batch(self):
        app = self.start()
        self.m.features = sleep.FEATS + ('stop_notes',)
        self.m.sessions['desk'] = [sleep.cold(i, 10, state='blocked', needs='Which?') for i in range(1, 21)]
        app.fleet.poll()

        def sample(label):
            start = time.process_time_ns()
            for _ in range(10):
                app.sessions()
            elapsed = time.process_time_ns() - start
            rss = int(Path('/proc/self/statm').read_text().split()[1]) * os.sysconf('SC_PAGE_SIZE')
            print('MEASURE', label, rss, elapsed, flush=True)

        sample('awake')
        for _ in range(20):
            if len(self.look(app)) >= 20:
                break
        self.assertCountEqual([r['sid'] for r in self.calls('stop')], [sleep.sid(i) for i in range(1, 21)])
        rows = app.sessions()['machines'][0]['sessions']
        self.assertEqual(sum(r['activity'] == 'needs' and r['status'] == 'stopped' for r in rows), 20)
        sample('asleep')
