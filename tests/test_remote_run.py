"""End-to-end tests for running one command on another computer against a #224 copy (#225)."""
import base64
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import threading
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'agent'))
sys.path.insert(0, str(ROOT / 'server'))
import sb  # noqa: E402
import server as srv  # noqa: E402
import workspace as ws_mod  # noqa: E402


def _git(cwd, *args):
    e = {k: v for k, v in os.environ.items() if not k.upper().startswith('GIT_')}
    e.update(
        GIT_AUTHOR_NAME='Test', GIT_AUTHOR_EMAIL='test@example.com',
        GIT_COMMITTER_NAME='Test', GIT_COMMITTER_EMAIL='test@example.com',
        GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
    )
    r = subprocess.run(['git', *args], cwd=str(cwd), env=e, capture_output=True, text=True)
    if r.returncode != 0:
        if args[0] in ('push', 'clone'):
            from tests.helpers import check_shell_denial
            check_shell_denial(r, 'the Git shell')
        raise RuntimeError(f'git {args} failed ({r.returncode}): {r.stderr}')
    return r.stdout


class _FakeFleet:
    def __init__(self, states, remote_run=None):
        self.state = states
        remote_run = remote_run or {}
        self.machines = {k: {'label': k.title(), **({'remote_run': True} if remote_run.get(k) else {})} for k in states}


class _FakeApp:
    def __init__(self, states, dispatch_rpc, state_dir, remote_run=None):
        self.fleet = _FakeFleet(states, remote_run=remote_run)
        self.dispatch_rpc = dispatch_rpc
        self.workspace = ws_mod.Workspace(self, state_dir, srv.HttpError)

    def _machine(self, name):
        if not isinstance(name, str) or name not in self.fleet.machines:
            raise srv.HttpError(400, 'unknown machine')
        return name

    def _label(self, name):
        return self.fleet.machines[name]['label']

    def _call(self, machine, req, timeout=30):
        res = self.dispatch_rpc(machine, req)
        if not res.get('ok'):
            raise srv.HttpError(400, res.get('error') or 'rpc failed')
        return res


class RemoteCommandTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-run-test-')).resolve()
        self._old_sb_home = sb.SB_HOME
        self._old_env = {k: os.environ.get(k) for k in ('HOME', 'SWITCHBOARD_HUB_URL', 'SWITCHBOARD_NODE_CONTROL')}
        self.addCleanup(self._restore_environment)
        os.environ['SWITCHBOARD_HUB_URL'] = 'http://127.0.0.1:1'
        os.environ['SWITCHBOARD_NODE_CONTROL'] = '127.0.0.1:1'

        self.machines = {}
        for m in ('laptop', 'studio'):
            h = self.tmp / m / 'home'
            c = h / 'Claude'
            s = h / '.switchboard'
            c.mkdir(parents=True)
            s.mkdir(parents=True)
            self.machines[m] = {'home': h, 'claude': c, 'sb_home': s}

        origin = self.tmp / 'origin.git'
        origin.mkdir()
        _git(origin, 'init', '--bare', '-b', 'main')

        self.src = self.machines['laptop']['claude'] / 'app'
        self.src.mkdir()
        _git(self.src, 'init', '-b', 'main')
        _git(self.src, 'remote', 'add', 'origin', str(origin))
        (self.src / 'version.txt').write_text('1.0.0\n', encoding='utf-8')
        (self.src / '.gitignore').write_text('.env\ndist/\n*.key\n', encoding='utf-8')
        _git(self.src, 'add', '.')
        _git(self.src, 'commit', '-m', 'init')
        _git(self.src, 'push', '-u', 'origin', 'main')

        self.dst = self.machines['studio']['claude'] / 'app'
        _git(self.machines['studio']['claude'], 'clone', str(origin), str(self.dst))

    def _restore_environment(self):
        sb.SB_HOME = self._old_sb_home
        for k, v in self._old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _run_on_machine(self, machine, req):
        info = self.machines[machine]
        sb.SB_HOME = info['sb_home']
        with (
            mock.patch.object(sb, 'machine_root', return_value=info['claude']),
            mock.patch.object(sb, 'user_home', return_value=info['home']),
            mock.patch.object(sb, 'look_root', return_value=info['claude']),
        ):
            return sb.rpc(req, 0)

    def _ended(self, app, rid):
        """The answer once the command has ended: a poll comes back as soon as there is output, which can be a moment before."""
        until = time.monotonic() + 20
        while True:
            r = app.workspace.poll_remote_run(rid, {'offset': ['0'], 'wait_s': ['5']})
            if r['done'] or time.monotonic() > until:
                return r
            time.sleep(0.05)

    def _make_app(self, studio_ok=True, studio_allowed=True):
        states = {
            'laptop': {'ok': True, 'platform': 'darwin', 'features': ['workspace_snap', 'remote_run']},
            'studio': {'ok': studio_ok, 'platform': 'darwin', 'features': ['workspace_snap', 'remote_run']},
        }
        agent_json = self.machines['studio']['sb_home'] / 'agent.json'
        if studio_allowed:
            agent_json.write_text(json.dumps({'remote_run': True}), encoding='utf-8')
        elif agent_json.exists():
            agent_json.unlink()
        return _FakeApp(states, self._run_on_machine, self.tmp / 'server_state', remote_run={'studio': studio_allowed})

    def test_snapshot_run_streams_output_and_fetches_artifact_while_blocking_keys(self):
        # Uncommitted edit + secret on Laptop
        (self.src / 'version.txt').write_text('2.0.0-rc1\n', encoding='utf-8')
        (self.src / '.env').write_text('LAPTOP_SECRET=stayhere123\n', encoding='utf-8')
        # Studio main checkout has its own file that must stay untouched
        (self.dst / 'version.txt').write_text('studio-local\n', encoding='utf-8')

        py_cmd = (
            "import os, pathlib, sys, time; "
            "v = pathlib.Path('version.txt').read_text().strip(); "
            "print('BUILDING ' + v, flush=True); "
            "time.sleep(0.15); "
            "pathlib.Path('dist').mkdir(exist_ok=True); "
            "pathlib.Path('dist/app.signed').write_text('SIGNED-' + v + '\\n'); "
            "pathlib.Path('signing.key').write_text('PRIVATE-SIGNING-MATERIAL\\n'); "
            "pathlib.Path('.env').write_text('STUDIO_TOKEN=neverleave999\\n'); "
            "print('DONE ' + v, flush=True)"
        )
        app = self._make_app()
        started = app.workspace.start_remote_run({
            'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': [sys.executable, '-c', py_cmd],
        })
        self.assertTrue(started['ok'], started)
        self.assertIn('.env', started['excluded_secrets'])
        run_id = started['run_id']

        # Stream output incrementally using offset -> next_offset
        chunks, offset = [], 0
        deadline = time.monotonic() + 15
        last = None
        while time.monotonic() < deadline:
            last = app.workspace.poll_remote_run(run_id, {'offset': [str(offset)], 'wait_s': ['2']})
            if last['output']:
                chunks.append(last['output'])
            offset = last['next_offset']
            if last['done'] and not last['truncated']:
                break
        self.assertIsNotNone(last)
        self.assertTrue(last['done'], last)
        self.assertEqual(last['state'], 'done')
        self.assertEqual(last['exit_code'], 0)
        full_out = ''.join(chunks)
        self.assertIn('BUILDING 2.0.0-rc1', full_out)
        self.assertIn('DONE 2.0.0-rc1', full_out)

        # Named non-secret artifact returns cleanly with matching sha256
        art = app.workspace.fetch_remote_file(run_id, {'path': ['dist/app.signed']})
        self.assertTrue(art['ok'], art)
        raw = base64.b64decode(art['b64'])
        self.assertEqual(raw, b'SIGNED-2.0.0-rc1\n')
        self.assertEqual(art['sha256'], hashlib.sha256(raw).hexdigest())

        from unittest.mock import Mock
        meter = Mock()
        meter.take.return_value = {'left': len(raw) - 1}
        admit = Mock(return_value=meter)
        with self.assertRaises(srv.HttpError) as refused:
            app.workspace.fetch_remote_file(run_id, {'path': ['dist/app.signed']}, admit=admit)
        self.assertEqual(refused.exception.code, 429)
        meter.pace.assert_not_called()
        meter.take.return_value = {'left': len(raw), 'slow': 5}
        self.assertEqual(app.workspace.fetch_remote_file(run_id, {'path': ['dist/app.signed']}, admit=admit), art)
        meter.take.assert_called_with(len(raw), True)
        meter.pace.assert_called_once_with(5)

        # Secret / key files and traversal attempts are strictly refused (keys stay on Studio)
        for blocked in ('signing.key', '.env', '../outside.txt'):
            with self.assertRaises(srv.HttpError) as ctx:
                app.workspace.fetch_remote_file(run_id, {'path': [blocked]})
            self.assertIn(ctx.exception.code, (400, 403), blocked)

        # Studio's main checkout stayed untouched
        self.assertEqual((self.dst / 'version.txt').read_text(encoding='utf-8'), 'studio-local\n')

        # Cleanup worktree via stop(drop=True)
        stopped = app.workspace.stop_remote_run(run_id, {'drop': True})
        if os.name == 'nt':
            self.assertTrue(stopped['drop_pending'])
        else:
            self.assertEqual(_git(self.dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

    def test_old_id_is_compacted_but_still_blocks_retry(self):
        service = ws_mod.Workspace(None, self.tmp, RuntimeError)
        folder = self.tmp / 'finished-runs'
        folder.mkdir()
        old = folder / 'r-000000000001'
        recent = folder / 'r-000000000002'
        old.touch()
        recent.touch()
        os.utime(old, (1, 1))
        service._compact_finished()
        self.assertFalse(old.exists())
        self.assertTrue(recent.exists())
        self.assertTrue(service._finished(old.name))
        self.assertFalse(service._finished('r-000000000003'))

    def test_lost_connection_idempotency_never_runs_twice(self):
        counter = self.tmp / 'count.log'
        cmd = [sys.executable, '-c', f"open({str(counter)!r}, 'a').write('tick\\n')"]
        run_id = 'r-112233445566'
        app = self._make_app()

        first = app.workspace.start_remote_run({
            'run_id': run_id, 'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': cmd,
        })
        self.assertTrue(first['ok'] and not first['again'], first)

        # Wait for first run to complete
        p = self._ended(app, run_id)
        self.assertTrue(p['done'] and p['exit_code'] == 0, p)

        # Retry at server layer with same run_id -> returns existing run, does not run twice
        second = app.workspace.start_remote_run({
            'run_id': run_id, 'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': cmd,
        })
        self.assertTrue(second['ok'] and second['again'], second)
        self.assertEqual(second['folder'], first['folder'])
        self.assertEqual(second['included_ignored'], first['included_ignored'])

        restarted = self._make_app()
        recovered = restarted.workspace.start_remote_run({
            'to': 'studio', 'run_id': run_id, 'command': cmd, 'reattach': True,
        })
        self.assertTrue(recovered['again'])
        with self.assertRaises(srv.HttpError):
            restarted.workspace.start_remote_run({
                'to': 'studio', 'run_id': 'r-000000000000', 'command': cmd, 'reattach': True,
            })

        # Retry directly at helper layer (simulating server restart after dropped reply) -> still does not run twice
        direct = self._run_on_machine('studio', {
            'verb': 'cmd_run', 'run_id': run_id, 'folder': first['folder'], 'command': cmd,
        })
        self.assertTrue(direct['ok'] and direct['again'], direct)

        lines = counter.read_text(encoding='utf-8').splitlines()
        self.assertEqual(lines, ['tick'])

    def test_darwin_snapshot_uses_mac_rules(self):
        self.assertEqual(self._make_app().workspace._target_os('studio'), 'macos')

    def test_bad_timeout_rejected_before_snapshot(self):
        app = self._make_app()
        with mock.patch.object(app.workspace, 'transfer') as transfer:
            for bad in (0, -1, 10 ** 500, float('inf')):
                with self.assertRaises(srv.HttpError) as refusal:
                    app.workspace.start_remote_run(dict(machine='laptop', to='studio', src_folder='app',
                                                        command='echo ok', timeout_s=bad))
                self.assertEqual(refusal.exception.code, 400)
            transfer.assert_not_called()

    def test_lost_command_reply_preserves_work_and_lookup(self):
        app = self._make_app()
        calls = []

        def lost(machine, req, timeout=30):
            calls.append(req['verb'])
            if req['verb'] == 'cmd_run':
                raise srv.HttpError(502, 'lost')
            return {'ok': True, 'state': 'running'}

        app._call = lost
        body = {'run_id': 'r-123456789abc', 'machine': 'laptop', 'src_folder': 'app',
                'to': 'studio', 'folder': 'app', 'command': 'echo ok'}
        work = {'snap_id': 's-0123456789ab', 'folder': 'snap:s-0123456789ab',
                'excluded_secrets': [], 'included_ignored': [], 'ignored_files': []}
        with mock.patch.object(app.workspace, 'transfer', return_value=work):
            with self.assertRaises(srv.HttpError):
                app.workspace.start_remote_run(body)
            self.assertTrue(app.workspace.start_remote_run(body)['again'])
        self.assertEqual(calls, ['cmd_run', 'cmd_poll'])

    def test_destination_own_rules_refuse_and_rollback(self):
        cfg_path = self.machines['studio']['sb_home'] / 'config.json'
        app = self._make_app()

        # Deny pattern on destination
        cfg_path.write_text(json.dumps({'remote_run': {'deny_patterns': ['curl', 'rm -rf']}}), encoding='utf-8')
        with self.assertRaises(srv.HttpError) as ctx:
            app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
                'command': 'curl https://example.com',
            })
        self.assertEqual(ctx.exception.code, 403)
        self.assertIn('rules', str(ctx.exception).lower())
        # Snapshot worktree was rolled back cleanly
        self.assertEqual(_git(self.dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

        # Allowlist on destination
        cfg_path.write_text(json.dumps({'remote_run': {'allow_patterns': ['^echo ok$']}}), encoding='utf-8')
        with self.assertRaises(srv.HttpError) as ctx2:
            app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
                'command': 'echo nope',
            })
        self.assertEqual(ctx2.exception.code, 403)
        ok_r = app.workspace.start_remote_run({
            'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': 'echo ok',
        })
        self.assertTrue(ok_r['ok'], ok_r)
        until = time.monotonic() + 20  # the output can be there a moment before the command has ended
        while True:
            poll = app.workspace.poll_remote_run(ok_r['run_id'], {'offset': ['0'], 'wait_s': ['5']})
            if poll['done'] or time.monotonic() > until:
                break
            time.sleep(0.05)
        self.assertTrue(poll['done'] and 'ok' in poll['output'], poll)

        # Disabled entirely on destination
        cfg_path.write_text(json.dumps({'remote_run': {'enabled': False}}), encoding='utf-8')
        with self.assertRaises(srv.HttpError) as ctx3:
            app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
                'command': 'echo ok',
            })
        self.assertEqual(ctx3.exception.code, 403)
        self.assertIn('does not allow', str(ctx3.exception).lower())

    def test_offline_computer_returns_plain_message(self):
        app = self._make_app(studio_ok=False)
        with self.assertRaises(srv.HttpError) as ctx:
            app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
                'command': 'echo hi',
            })
        self.assertEqual(ctx.exception.code, 409)
        self.assertIn('offline', str(ctx.exception).lower())

    def test_only_the_enabled_computer_gets_the_grant(self):
        fleet = srv.fleet_mod.Fleet([{'name': 'work', 'target': 'node:work'},
                                    {'name': 'personal', 'target': 'node:personal'}], lambda *args: None)
        fleet.set_answers('work', 'remote_run', True)
        self.assertTrue(fleet._list_req(fleet.machines['work'])['remote_run'])
        self.assertFalse(fleet._list_req(fleet.machines['personal']).get('remote_run'))
        fleet.set_answers('work', 'remote_run', False)
        self.assertFalse(fleet._list_req(fleet.machines['work']).get('remote_run'))

    def test_remote_run_is_off_by_default_and_tools_cannot_enable_it(self):
        # Off by default at server layer (no Settings grant)
        app = self._make_app(studio_allowed=False)
        with self.assertRaises(srv.HttpError) as ctx:
            app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
                'command': 'echo hi',
            })
        self.assertEqual(ctx.exception.code, 403)
        self.assertIn('settings', str(ctx.exception).lower())
        # No snapshot worktree was created when refused
        self.assertEqual(_git(self.dst, 'for-each-ref', 'refs/switchboard/snap/').strip(), '')

        # Local policy may narrow but never grant permission.
        (self.machines['studio']['sb_home'] / 'config.json').write_text(
            json.dumps({'remote_run': {'enabled': True}}), encoding='utf-8')
        direct = self._run_on_machine('studio', {
            'verb': 'cmd_run', 'run_id': 'r-aabbccddeeff', 'folder': 'app', 'command': 'echo hi',
        })
        self.assertFalse(direct['ok'])
        self.assertIn('settings', direct['error'].lower())

        # Non-app origins (MCP tool / chat / agent) cannot enable remote_run on the server
        fake_srv = srv.App.__new__(srv.App)
        fake_srv._machine_edits = threading.Lock()
        for bad_origin in ('mcp', 'tool', 'agent', 'hook', ''):
            with self.assertRaises(srv.HttpError) as ctx_o:
                fake_srv.machines_post({'op': 'remote_run', 'machine': 'studio', 'remote_run': True}, origin=bad_origin)
            self.assertEqual(ctx_o.exception.code, 403)

    def test_symlink_secret_fetch_blocked_output_masks_keys_and_owner_only_perms(self):
        from tests.helpers import fixture_symlink
        app = self._make_app(studio_allowed=True)
        secret_tok = 'sk-' + 'ant-api03-' + '1234567890abcdefghijklmnopqrstuvwxyz1234567890'
        py_cmd = (
            "import os, pathlib; "
            "pathlib.Path('.env').write_text('FOO=bar\\n'); "
            f"print('TOKEN=' + {secret_tok!r}, flush=True)"
        )
        started = app.workspace.start_remote_run({
            'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': [sys.executable, '-c', py_cmd],
        })
        self.assertTrue(started['ok'], started)
        rid = started['run_id']
        poll = self._ended(app, rid)
        self.assertTrue(poll['done'], poll)
        # Printed secret is masked before leaving the computer
        self.assertNotIn(secret_tok, poll['output'])
        self.assertIn(sb.REDACTED, poll['output'])

        # Symlink pointing at .env cannot be fetched even under a benign name
        run_dir = self.machines['studio']['sb_home'] / 'runs' / rid
        cwd = Path(sb._run_meta_read(run_dir)['cwd'])
        self.assertIn(self.tmp, cwd.resolve().parents)
        self.assertTrue((cwd / '.env').is_file())
        with self.subTest(link='secret alias'):
            fixture_symlink('.env', cwd / 'artifact.bin')
            with self.assertRaises(srv.HttpError) as ctx:
                app.workspace.fetch_remote_file(rid, {'path': ['artifact.bin']})
            self.assertIn(ctx.exception.code, (400, 403))
            self.assertIn('symlink', str(ctx.exception).lower())

        # Run directory, metadata, and output log are owner-only on POSIX
        if os.name != 'nt':
            self.assertEqual(run_dir.stat().st_mode & 0o077, 0)
            self.assertEqual((run_dir / 'meta.json').stat().st_mode & 0o077, 0)
            self.assertEqual((run_dir / 'output.log').stat().st_mode & 0o077, 0)

    def test_late_open_keeps_new_run_lookup(self):
        ws = self._make_app().workspace
        rid = 'r-0123456789ab'
        ws._runs[rid] = {'dst': 'work'}
        ws._take_runs({rid: {'dst': 'old'}, 'r-aaaaaaaaaaaa': {'dst': 'personal'}}, None)
        self.assertEqual(ws._runs[rid]['dst'], 'work')
        self.assertIn('r-aaaaaaaaaaaa', ws._runs)

    def test_poll_reopens_history_after_temporary_failure(self):
        app = self._make_app()
        ws = app.workspace
        rid = 'r-0123456789ab'
        def restored():
            ws._take_runs({rid: {'dst': 'studio'}}, None)
            return True
        with mock.patch.object(ws._runs_mem, 'open', side_effect=restored), mock.patch.object(
                app, '_call', return_value={'ok': True, 'state': 'running'}):
            self.assertEqual(ws.poll_remote_run(rid)['machine'], 'studio')

    def test_remote_run_lookup_survives_server_restart(self):
        app1 = self._make_app(studio_allowed=True)
        started = app1.workspace.start_remote_run({
            'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app',
            'command': [sys.executable, '-c', 'print("after-restart", flush=True)'],
        })
        rid = started['run_id']
        # New Workspace instance reading state_dir/remote_runs.json (simulating server restart)
        app2 = self._make_app(studio_allowed=True)
        poll = self._ended(app2, rid)
        self.assertTrue(poll['done'], poll)
        self.assertIn('after-restart', poll['output'])

    def test_stop_with_drop_defers_worktree_cleanup_until_worker_exits(self):
        app = self._make_app(studio_allowed=True)
        calls = []
        state = {'done': False}

        def fake_call(machine, req, timeout=30):
            calls.append(req['verb'])
            if req['verb'] == 'cmd_run':
                return {'ok': True, 'state': 'running', 'done': False}
            if req['verb'] == 'cmd_stop':
                return {'ok': True, 'state': 'stopping', 'done': False}
            if req['verb'] == 'cmd_poll':
                return {'ok': True, 'state': 'stopped' if state['done'] else 'stopping', 'done': state['done'],
                        'run_id': req['run_id'], 'snap_id': work['snap_id'], 'keep_work': False, 'output': ''}
            if req['verb'] == 'ws_drop':
                return {'ok': True}
            return {'ok': True}

        app._call = fake_call
        work = {'snap_id': 's-0123456789ab', 'folder': 'snap:s-0123456789ab',
                'excluded_secrets': [], 'included_ignored': [], 'ignored_files': []}
        with mock.patch.object(app.workspace, 'transfer', return_value=work):
            started = app.workspace.start_remote_run({
                'machine': 'laptop', 'src_folder': 'app', 'to': 'studio', 'folder': 'app', 'command': 'sleep 30',
            })
        rid = started['run_id']
        # Stop requested while worker is still shutting down -> does NOT drop prematurely, marks drop_pending
        stopped = app.workspace.stop_remote_run(rid, {'drop': True})
        self.assertTrue(stopped.get('drop_pending'))
        self.assertNotIn('ws_drop', calls)

        with mock.patch.object(app, '_call', return_value={'ok': True, 'done': True, 'keep_work': True}) as ask:
            app.workspace.poll_remote_run(rid)
            self.assertEqual(ask.call_count, 1)
        for fields in ({'snap_id': work['snap_id']}, {'snap_id': 's-000000000000', 'keep_work': False}):
            with mock.patch.object(app, '_call', return_value=dict(fields, ok=True, done=True, run_id=rid)) as ask:
                result = app.workspace.poll_remote_run(rid)
                self.assertEqual(ask.call_count, 1, fields)
                self.assertTrue(result['drop_pending'])
        # Once worker finishes, the next poll automatically drops the snapshot worktree
        state['done'] = True
        polled = app.workspace.poll_remote_run(rid, {'offset': ['0'], 'wait_s': ['0']})
        self.assertTrue(polled.get('done'))
        self.assertTrue(polled.get('dropped'))
        self.assertEqual(calls.count('ws_drop'), 1)

    def test_crashed_command_worker_marks_run_done_on_poll_and_stop(self):
        rid = 'r-deadbeef0001'
        run_dir = self.machines['studio']['sb_home'] / 'runs' / rid
        run_dir.mkdir(parents=True)
        (run_dir / 'output.log').write_text('partial output\n', encoding='utf-8')
        # Record a worker pid that is no longer running and no done flag
        (run_dir / 'meta.json').write_text(json.dumps({
            'run_id': rid, 'cwd': str(self.dst), 'folder': 'app',
            'snap_id': None, 'state': 'running', 'done': False, 'exit_code': None,
            'worker_pid': 99999999, 'pid': 99999998, 'started_at': time.time() - 5,
        }), encoding='utf-8')
        with mock.patch.object(sb, '_pid_alive', return_value=False):
            polled = self._run_on_machine('studio', {'verb': 'cmd_poll', 'run_id': rid, 'offset': 0})
            self.assertTrue(polled['ok'], polled)
            self.assertTrue(polled['done'])
            self.assertTrue(polled['keep_work'])
            self.assertEqual(polled['state'], 'failed')
            self.assertIn('partial output', polled['output'])

        # Same check for cmd_stop on a crashed worker
        rid2 = 'r-deadbeef0002'
        run_dir2 = self.machines['studio']['sb_home'] / 'runs' / rid2
        run_dir2.mkdir(parents=True)
        (run_dir2 / 'meta.json').write_text(json.dumps({
            'run_id': rid2, 'cwd': str(self.dst), 'folder': 'app',
            'snap_id': None, 'state': 'running', 'done': False, 'exit_code': None,
            'worker_pid': 99999999, 'started_at': time.time() - 5,
        }), encoding='utf-8')
        with mock.patch.object(sb, '_pid_alive', return_value=False):
            stopped = self._run_on_machine('studio', {'verb': 'cmd_stop', 'run_id': rid2})
            self.assertTrue(stopped['ok'], stopped)
            self.assertTrue(stopped['done'])
            self.assertTrue(stopped['keep_work'])

        # Old completed records did not establish that the process group was gone.
        (run_dir2 / 'meta.json').write_text(json.dumps({'run_id': rid2, 'done': True, 'state': 'failed'}))
        self.assertTrue(self._run_on_machine('studio', {'verb': 'cmd_stop', 'run_id': rid2})['keep_work'])


if __name__ == '__main__':
    unittest.main()
