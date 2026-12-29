"""Cross-request trials for paths.py. Only in a disposable home."""
import json
import sys
from unittest.mock import patch

from tests import test_activity as activity, test_answer_server as answers
from tests import test_failover as carry, test_master as master, test_prep as prep
from tests import test_handover_server as moves, test_ideas_44 as ideas
from tests import test_projects as projects, test_project_notes as notes, test_shared_files as shared
from tests import test_codex_chats as chats, test_search as search, test_updates as updates
from tests import test_workspace as workspace, test_install_setup as setup, test_auto as auto


class Copies(carry.FailoverTests):
    def test_trial(self):
        self.fo.checkpoint('laptop', carry.SID1, explicit=True)
        self.state['laptop']['online'] = False
        call = self.app._call_fn
        guards = []

        def custom(machine, req):
            if req['verb'] == 'ws_guard' and not req.get('release'):
                guards.append(machine)
                if len(guards) == 1:
                    raise OSError('offline')
            result = call(machine, req)
            if req['verb'] == 'ws_apply':
                result['paused'] = False
            return result

        self.app._call_fn = custom
        fork = self.fo.carry_on(dict(machine='laptop', sid=carry.SID1))['fork']
        ws = carry.workspace_mod.Workspace(self.app, self.cfg_dir, carry.FakeHttpError)
        self.state['laptop']['online'] = True
        for stage in ('active', 'diverged', 'resolved'):
            if stage == 'resolved':
                self.fo.resolve(dict(fork_id=fork['id'], choice='keep_moved'))
            self.fo.after_poll()
            row, = self.fo.summary()['forks']
            self.assertEqual(row['state'], stage)
            if stage == 'diverged':
                self.assertIn('Direct pushes from Studio are not paused', row['warning'])
            for machine, folder in [('studio', fork['dst_folder']), ('laptop', 'app')]:
                for command in ('git push origin main', 'fly deploy'):
                    body = dict(to=machine, folder=folder, command=command, carry_work=False)
                    if stage == 'resolved' and machine == 'studio':
                        self.assertTrue(ws.start_remote_run(body)['ok'])
                    else:
                        with self.assertRaises(carry.FakeHttpError) as err:
                            ws.start_remote_run(body)
                        self.assertEqual(err.exception.extra.get('need'), 'resolve_failover')
        self.assertEqual([m for m, r in self.calls if r['verb'] == 'cmd_run'], ['studio'] * 2)


class Workers(master.MasterAgentServerTest):
    def test_trial(self):
        app = self.make()
        app.post('/api/prefs', {'show_all_chats': True})
        job = app.post('/api/master', dict(goal='Build', folder='repo', machine='studio'))['job']
        boss = job['master']['sid']
        start = {'do': 'start', 'from': dict(machine='studio', sid=boss), 'task': 'Review', 'machine': 'studio'}
        worker = app.post('/api/master/tool', start)['worker']['sid']
        for row in self.stub.sessions['studio']:
            if row['sid'] == worker:
                row.update(status='waiting', needs='Which file?')
            else:
                row.update(status='idle')
        app = self.make(stub=self.stub, state=self.state)
        with patch.object(app, 'message', return_value={'ok': True}) as sent:
            app.feat.master.after_poll()
            sent.assert_called_once()
            self.assertIn(boss, str(sent.call_args))
        snap = app.sessions()
        self.assertEqual(snap['summary']['sessions'], 1)
        sessions = [s for m in snap['machines'] for s in m['sessions']]
        self.assertEqual([s['sid'] for s in sessions], [boss])
        self.assertNotEqual(sessions[0]['status'], 'waiting')
        app.post('/api/tabs', {'device': 'screen', 'tabs': ['studio:' + sid for sid in (boss, worker)]})
        self.assertEqual(app.feat.reaper.tab_keys(), {'studio/' + boss})
        hits = app.get('/api/search', {'q': ['repo']})['chats']
        self.assertEqual([s['sid'] for s in hits], [boss])
        detail = app.get('/api/master/' + job['id'])['job']
        self.assertIn('Which file?', detail['workers'][0]['question']['text'])


class Questions(answers.AnswerServerTest):
    def test_trial(self):
        app = self.chat(agent='codex', status='busy')
        self.m.said['busy'] = dict(live=True, replying=True, summary='Still replying.')
        base = dict(machine='desk', sid=answers.SID)
        msg = dict(base, id='message-1', text='Check this')
        busy = app.busy
        observations = []

        def check(*args, **kwargs):
            observations.append(len(self.m.got('resume')))
            reply = busy(*args, **kwargs)
            self.m.said['busy'] = {}
            self.m.row.update(status='idle')
            return reply

        with patch.object(app, 'busy', check):
            receipt = app.post('/api/message', msg, answers.APP)
            self.assertEqual(self.wait(app, receipt['job'])['state'], 'done')
        self.assertEqual(observations[:2], [0, 0])
        self.assertEqual([x['prompt'] for x in self.m.got('resume')], ['Check this'])
        replacement = 'q-' + 'b' * 32
        self.m.said['asks'] = dict(asks=[dict(id=replacement, kind='permission')])
        for qid in (answers.QID, replacement):
            self.m.row.update(status='waiting', asks=[dict(id=qid)])
            app.fleet.poll()
            self.fails(409, app, '/api/answer', dict(base, id=answers.QID, choice='allow'), answers.APP)
            self.fails(409, app, '/api/message', dict(base, id='message-2', text='yes'), answers.APP)
        self.assertFalse(self.m.got('answer'))
        self.assertEqual(len(self.m.got('resume')), 1)


class Prepare(prep.ProjectPrepTests):
    def test_trial(self):
        root = self._proj()
        tool = self.home / 'tool'
        tool.write_bytes(b'unchanged')
        (root / '.devcontainer').mkdir()
        command = [sys.executable, 'setup_local.py']
        (root / '.devcontainer/devcontainer.json').write_text(
            json.dumps(dict(postCreateCommand=command)), encoding='utf-8')
        (root / 'setup_local.py').write_text(
            "with open('runs', 'ab') as out: out.write(b'x')", encoding='utf-8')
        (root / '.env.example').write_text('TRIAL_ONLY_KEY=example-value', encoding='utf-8')
        body = dict(folder='demo')
        plan = prep.sb.project_prep_plan(body)
        self.assertEqual(plan['missing_keys'], ['TRIAL_ONLY_KEY'])
        self.assertNotIn('example-value', str(plan))
        (root / '.env').write_text('TRIAL_ONLY_KEY=private-value', encoding='utf-8')
        plan = prep.sb.project_prep_plan(body)
        self.assertTrue(plan['needs_approval'])
        with self.assertRaises(prep.sb.RpcError):
            prep.sb.project_prep_run(dict(body, plan_hash=plan['plan_hash'], approved_commands=[]))
        self.assertFalse((root / 'runs').exists())
        result = prep.sb.project_prep_run(dict(body, plan_hash=plan['plan_hash'], approved_commands=[command]))
        self.assertTrue(result['ready'])
        warm = prep.sb.project_prep_plan(body)
        self.assertTrue(warm['ready'])
        self.assertFalse(warm['needs_approval'])
        self.assertNotIn('private-value', str(warm))
        self.assertEqual((root / 'runs').read_bytes(), b'x')
        self.assertEqual(tool.read_bytes(), b'unchanged')


class Feed(activity.ActivityTest):
    def test_trial(self):
        self.test_records_all_categories_without_pushing()
        before = self.act.view()['items']
        self.act.post(dict(op='read', id=before[0]['id']))
        other = activity.activity_mod.Activity(self.app, activity.HttpError)
        rows = other.view()['items']
        self.assertEqual(other.view()['unread'], 3)
        self.assertTrue(rows[0]['read'])
        self.assertEqual([r['id'] for r in rows], [r['id'] for r in before])
        for row in rows:
            self.assertEqual(row['url'], '/s/{machine}/{sid}'.format(**row))
        self.app.now += (other.keep_days + 1) * 86400
        self.assertEqual(other.view()['items'], [])
        self.assertEqual(activity.activity_mod.Activity(self.app, activity.HttpError).view()['unread'], 0)


class Transfer(moves.ContinueMoveServerTest):
    def test_trial(self):
        import base64
        app, pair = self.setup_pair()
        parts = []

        def interrupt(target, req, timeout, result):
            if req['verb'] != 'export_chat' or req.get('kind') == 'summary' or req.get('cleanup'):
                return
            parts.append(req.get('offset', 0))
            if len(parts) > 1:
                return dict(ok=False, error='Interrupted')
            return dict(ok=True, agent='claude', kind='native', export_id='ee1122334455',
                        src_sid=moves.SID, src_cwd='/tmp/a', data=base64.b64encode(b'part').decode('ascii'),
                        offset=0, next_offset=4, total_bytes=8, raw_bytes=8, done=False, sha256='a' * 64, carry={})

        pair.hook = interrupt
        body = dict(machine='desk', sid=moves.SID, to='tower', folder='moved')
        path = '/api/continue'
        failed = self.wait(app, app.post(path, dict(body, mode='whole'))['job'])
        self.assertEqual(parts[:2], [0, 4])
        self.assertEqual(failed['state'], 'error')
        self.assertFalse(pair.got('supersede'))
        self.assertEqual([r.get('stage') for r in pair.got('import_chat')], ['chunk'])
        self.assertTrue(app.post(path, dict(body, preview=True))['choices'][0]['available'])
        retry = self.wait(app, app.post(path, dict(body, mode='summary'))['job'])
        self.assertEqual(retry['state'], 'done', retry)
        self.assertEqual(len(pair.got('supersede')), 1)


class Watch(ideas.WatchTest):
    def test_trial(self):
        self.act('fix', event=self.token)
        self.app.jobs['j'] = dict(state='error')
        self.service.watch_view(self.local, 'node', self.body['sid'])
        self.app.jobs.clear()
        self.service._ask.return_value['gh'] = 'limit'
        with self.assertRaises(ideas.Refused):
            self.service._scan_watch(self.url, self.watch)
        self.service._ask.return_value['gh'] = 'ok'
        self.batch['events'] = ['review-3', 'review-3', 'check-2']
        for _ in range(2):
            self.batch['events'].reverse()
            self.service._scan_watch(self.url, self.watch)
            events = self.service.watch_view(self.local, 'node', self.body['sid'])['watch_events']
            self.assertEqual(len(events), 2)
            row, = [r for r in events if r['id'] == self.token]
            self.assertIn('failed', row['result'])
            self.assertFalse(row['preview'])
            self.assertNotIn('watch_events', self.service.watch_view(self.local, 'node', 'b' * 36))
        self.assertEqual(self.app.message.call_args.args[0]['sid'], self.body['sid'])
        self.app.message.assert_called_once()


class Files(shared.ServerSharedFilesTest):
    def test_trial(self):
        for agent, name in [('claude', 'CLAUDE.md'), ('codex', 'AGENTS.md')]:
            rel = '.' + agent + '/' + name
            src, dst = (self.homes[m] / rel for m in ('studio', 'laptop'))
            src.parent.mkdir(exist_ok=True)
            body = dict(id=agent + ':' + name, source='studio')
            def post(op, **extra):
                return self.app.post('/api/shared_files/' + op, dict(body, **extra), ua='SwitchboardDesktop/1')
            for path in ('/Users/example/project', '/home/example/project', r'C:\Users\example\project'):
                src.write_text('Work in ' + path, encoding='utf-8')
                diff = post('diff')
                approved = dict(source_sha256=diff['source_sha256'],
                                expected={r['machine']: r['target_sha256'] for r in diff['diffs']})
                self.assertEqual(post('apply', **approved)['written'], ['laptop'])
                self.assertEqual(dst.read_bytes(), src.read_bytes())
            before = dst.read_bytes()
            secret = 'sk-' + 'ant-RealLookingSecret999999'
            src.write_text(secret, encoding='utf-8')
            with patch.object(self.sb, 'rpc_sync_file_write', wraps=self.sb.rpc_sync_file_write) as write:
                for op, extra in [('diff', {}), ('apply', approved)]:
                    with self.assertRaises(shared.server.HttpError) as err:
                        post(op, **extra)
                    self.assertNotIn(secret, str(err.exception))
                write.assert_not_called()
            self.assertEqual(dst.read_bytes(), before)


class Notes(notes.ProjectNotesTest):
    def test_trial(self):
        source = self.note_file('laptop', 'Second')
        source.with_name('other.md').write_text('Other', encoding='utf-8')
        self.note_file('tower', 'Second')
        self.down.add('tower')
        self.app.fleet.poll()

        def read():
            return self.app.get('/api/project_notes', dict(machine=['studio'], sid=[self.studio_sid]))

        def change(row, action):
            self.app.post('/api/shared_files/note', dict(machine='studio', sid=self.studio_sid,
                          action=action, revision=read()['revision'], note_id=row['note_id']), ua='SwitchboardDesktop/1')

        rows = read()['notes']
        self.assertEqual({r['text'] for r in rows}, {'Second', 'Other'})
        for row in rows:
            change(row, 'project')
        saved = read()['notes']
        self.assertEqual(len(saved), 2)
        self.assertTrue(all(r['scope'] == 'project' and r['agent'] == 'codex' for r in saved))
        change(rows[0], 'remove_source')
        self.app.feat.syncfiles.mem.loaded = False
        self.down.clear()
        self.app.fleet.poll()
        self.assertEqual(read()['notes'], [])
        self.note_file('tower', 'Edited')
        new, = read()['notes']
        self.assertEqual((new['text'], new['agent'], new['machine']), ('Edited', 'codex', 'tower'))
        self.assertFalse(new.get('conflicts'))


class Projects(projects.Server):
    def test_trial(self):
        self.rows['tower'] = [projects.row('app')]
        self.look()
        a, b = [q['id'] for q in self.view()]
        self.assertIn(b, self.view()[0]['maybe_same'])
        self.post(op='join', projects=[a, b])
        self.assertEqual(len(self.view()), 1)
        self.rows['tower'] = [dict(folder='app', git=False, unread=True)]
        self.look()
        self.assertTrue(any(c.get('unread') for c in self.view()[0]['copies']))
        self.post(op='undo', project=a)
        self.assertEqual(len(self.view()), 2)
        self.assertFalse(any(q['maybe_same'] for q in self.view()))
        self.post(op='join', projects=[a, b])
        self.post(op='split', project=a, copies=[dict(machine='tower', folder='app')])
        self.rows['tower'] = []
        self.look()
        self.assertFalse(any(q['maybe_same'] for q in self.view()))
        self.assertFalse(any(c['machine'] == 'tower' for q in self.view() for c in q['copies']))


class History(search.SearchBase):
    def test_trial(self):
        old = chats.SID_OLD
        rows = [dict(id=old, timestamp=chats._iso(chats.NOW - 700), instructions=None),
                dict(record_type='state'),
                dict(type='message', role='user', content=[
                    dict(type='input_text', text=f'<environment_context>\n<cwd>{self.cwd}</cwd>\n</environment_context>')]),
                dict(type='message', role='user', content=[dict(type='input_text', text='Fix it')]),
                dict(type='function_call', name='shell', call_id='c1',
                     arguments=json.dumps(dict(command=['apply_patch', chats.PATCH]))),
                dict(type='function_call_output', call_id='c1', output='Success. Updated the following files:\nM src/a.py')]
        self.write(rows, old, sub='sessions/2025/06/01', name=f'rollout-2025-06-01T10-00-00-{old}.jsonl')
        self.write(self.items_chat())
        expected = {old, chats.SID_X}
        history = chats.HistoryTest.browse(self)
        results = self.find('Fix', agent='codex')['chats']
        self.assertEqual(set(history), expected)
        self.assertEqual({c['sid'] for c in results}, expected)
        for hit in results:
            sid = hit['sid']
            for params in ({}, dict(at=hit['hits'][0]['o'])):
                items = self.rpc('transcript', sid, **params)['items']
                self.assertTrue(any(i['k'] == 'tool' for i in items))
                self.assertTrue(any(i['k'] == 'result' and i.get('patch') for i in items))


class Usage(master.MasterAgentServerTest):
    def test_trial(self):
        app = self.make()
        body = dict(goal='Count', folder='repo', machine='studio', limits=dict(usage_tokens=100))
        est = app.post('/api/master/estimate', dict(body, planned_workers=1))
        self.assertEqual(est['estimate']['planned_workers'], 1)
        job = app.post('/api/master', body)['job']
        path = '/api/master/' + job['id']
        original = self.stub.sessions['studio'][0]
        original.update(tokens=10, status='stopped')
        app.fleet.poll()
        app.feat.master.after_poll()
        replacement = app.post(path + '/replace_master', dict(expected_job=job['master']['job']))['job']
        boss = replacement['master']['sid']
        self.stub.sessions['studio'][-1]['tokens'] = 30
        app.fleet.poll()
        who = dict(machine='studio', sid=boss)
        start = {'from': who, 'do': 'start', 'task': 'Check', 'machine': 'studio'}
        worker = app.post('/api/master/tool', start)['worker']
        self.stub.sessions['studio'][-1]['tokens'] = 60
        app.fleet.poll()
        app.feat.master.after_poll()
        for current in (app, self.make(stub=self.stub, state=self.state)):
            detail = current.get(path)['job']
            self.assertEqual(detail['limits'], est['limits'])
            self.assertEqual(detail['usage']['master_tokens'], 40)
            self.assertEqual(detail['usage']['by_worker'][worker['id']]['tokens'], 60)
            self.assertEqual(detail['usage']['total_tokens'], 100)
            self.assertEqual(detail['limit_hit']['kind'], 'usage_tokens')
            with self.assertRaisesRegex(master.server.HttpError, 'Token limit'):
                current.post('/api/master/tool', dict(start, task='Extra'))
        self.assertEqual(len(self.stub.calls_of('start')), 3)


class Collision(workspace.WorkspaceSnapshotTests):
    def test_trial(self):
        from unittest.mock import Mock
        sb = workspace.sb
        git = Mock(gdir=self.tmp, cut=False, subs=[], files=['Readme.txt'])
        git.run.return_value = (0, b'', b'')
        git.text.return_value = None
        with patch.object(sb, '_ws_has_lfs', return_value=False), patch.object(
                sb, '_ws_is_partial_missing', return_value=False), patch.object(sb, '_git_new', return_value=['README.txt']):
            for target in ('macos', 'windows'):
                with self.assertRaisesRegex(sb.RpcError, 'letter case'):
                    sb._ws_preflight(git, self.tmp, target)
            self.assertEqual(sb._ws_preflight(git, self.tmp, 'linux')[-1], ['README.txt'])


class Notices(updates.ItemsTest):
    def test_trial(self):
        tower = dict(name='tower', online=False, versions=dict(agent='old'))
        desk = dict(name='desk', online=True, versions=dict(agent='old'))
        items = self.helpers(tower, desk)
        later = updates.updates.put_off({}, items[0])
        failed = self.server(state=dict(version='0.9.24', ok=False, error='Update refused'))
        rows = updates.updates.finish(items + [failed], later, dict(tower=1, desk=2))
        self.assertEqual([(r['state'], r['chats']) for r in rows], [('off', 1), ('ready', 2), ('failed', 3)])
        self.assertFalse(rows[0]['can'])
        self.assertEqual(rows[-1]['error'], 'Update refused')
        tower['online'] = True
        desk['versions']['agent'] = updates.MINE
        left, = updates.updates.finish(self.helpers(tower, desk), later, dict(tower=1))
        self.assertTrue(left['later'] and left['chats_keep'])
        self.assertEqual(left['state'], 'ready')
        tower['versions']['agent'] = updates.MINE
        self.assertEqual(self.helpers(tower, desk), [])


class Options(setup.Choosing):
    def test_trial(self):
        api = setup.FakeApi()
        self.run_step(api, '')
        self.assertEqual(api.on(), [])
        snapshot = json.loads(json.dumps(api.raw))
        snapshot['options_seen'].remove('notifications')
        upgraded = setup.FakeApi(snapshot)
        offered = setup.options.setup_view(upgraded.raw)['options']
        self.assertFalse(next(o for o in offered if o['key'] == 'notifications')['on'])
        self.run_step(upgraded, '')
        self.assertEqual(upgraded.on(), [])
        self.assertIn('notifications', upgraded.raw['options_seen'])


class Sleeping(auto.AutoServer):
    def test_trial(self):
        app = self.make(on=('tower',))
        self.f.down.add('tower')
        app.fleet.poll()
        from tests.test_dispatch import FROM
        for path, body in [('/api/dispatch', {'from': dict(machine='desk', sid=FROM), 'task': 'Read notes'}),
                           ('/api/route', dict(prompt='Read notes', rules=True)),
                           ('/api/new', dict(machine='auto', prompt='Read notes'))]:
            with self.assertRaises(auto.server.HttpError) as err:
                app.post(path, body)
            self.assertEqual(err.exception.extra.get('offline'), ['tower'], (path, str(err.exception)))

        self.assertFalse(any(r['verb'] == 'start' for _, r in self.f.calls))
        with self.assertRaises(auto.server.HttpError) as unavailable:
            app.post('/api/new', dict(machine='auto', prompt='requires Xcode'))
        self.assertNotIn('offline', unavailable.exception.extra)


class Return(moves.HandoverServerTest):
    def test_trial(self):
        for source, target in [('claude', 'codex'), ('codex', 'claude')]:
            app = self.app(agent=source)
            job = self.wait(app, self.ask(app, agent=target, say='Continue')['job'])
            self.assertEqual(job['state'], 'done', job)
            self.assertEqual([r['sid'] for r in self.m.got('stop')], [moves.SID])
            self.m.row.update(status='stopped')
            self.m.more = [moves.sess(moves.NEW, title='New', agent=target, kind='background', status='idle')]
            app.fleet.poll()
            self.m.result = dict(sid=moves.SID)
            request = dict(machine='desk', sid=moves.SID, verb='resume')
            reply = app.post('/api/action', request, 'SwitchboardDesktop/1')
            resumed = self.wait(app, reply['job'])
            self.assertEqual((resumed['state'], resumed['sid']), ('done', moves.SID))
            writes = [(r['verb'], r.get('sid')) for r in self.m.calls if r['verb'] in ('start', 'resume', 'stop')]
            self.assertEqual(writes, [('start', moves.SID), ('stop', moves.SID), ('resume', moves.SID)])


class Roles(master.MasterAgentServerTest):
    def test_trial(self):
        app = self.make()
        job = app.post('/api/master', dict(goal='Review', agent='codex', machine='studio', folder='repo'))['job']
        boss = job['master']['sid']
        who = dict(machine='studio', sid=boss)
        worker = app.post('/api/master/tool', {'from': who, 'do': 'start', 'machine': 'studio',
                                              'task': 'Edit file', 'agent': 'codex'})['worker']
        self.assertEqual(worker['state'], 'working')
        master_req, worker_req = self.stub.calls_of('start', 'studio')
        sb = master.sb_mod
        for launch, sid, should_block in [(master_req, boss, True), (worker_req, worker['sid'], False)]:
            rec = dict(sid=sid, cwd=launch['folder'], account='work', master_job=launch.get('master_job', False))
            argv = sb.codex_argv(dict(rec, opts=dict(sandbox='workspace-write')), 'codex')
            self.assertEqual(argv[argv.index('-s') + 1], 'read-only' if should_block else 'workspace-write')
            with patch.object(sb, 'codex_run_get', return_value=rec), patch.object(sb, 'chat_starts', return_value=True), \
                    patch.object(sb, 'mcp_tool', return_value=({'ok': True}, False)) as send:
                _, refused = sb.codex_tool('a' * 20)('run_on', dict(machine='studio', task='Edit file'))
                self.assertEqual(refused, should_block)
                self.assertEqual(send.call_count, int(not should_block))


class OtherAgents(auto.AutoAllAgents):
    def test_trial(self):
        app = self._ready_fleet()
        app.fleet.state['desk']['online'] = False
        app.fleet.state['tower']['accounts'][1]['signed_in'] = False
        for agent in ('codex', 'opencode'):
            with self.assertRaises(auto.server.HttpError) as err:
                app.post('/api/new', dict(machine='auto', agent=agent, prompt='Check notes'))
            self.assertEqual(err.exception.extra.get('offline'), ['desk'], str(err.exception))
        self.assertFalse(self.f.verbs('start'))


class Correction(auto.AutoServer):
    def test_trial(self):
        app = self.make()
        projects_api = app.feat.projects
        projects_api.seen = {m: {'folders': [dict(folder='repo', key='r:demo', git=True)]}
                             for m in ('desk', 'tower')}
        projects_api._map = None
        body = dict(folder='repo', prompt='Check notes')
        first = app.post('/api/route', dict(body, rules=True))
        other = 'tower' if first['machine'] == 'desk' else 'desk'
        job = app.post('/api/new', dict(body, machine=other))
        self.assertEqual(self.wait(job['job'])['state'], 'done')
        self.assertIsNone(projects_api.auto_copy('repo'))
        project = projects_api.project_of(other, 'repo')
        rule = dict(op='auto', project=project, folder='repo', machine=other)
        with self.assertRaises(auto.server.HttpError):
            app.post('/api/projects', rule)
        self.assertIsNone(projects_api.auto_copy('repo'))
        app.post('/api/projects', rule, 'SwitchboardDesktop/1')
        self.assertEqual(projects_api.auto_copy('repo'), (other, 'repo'))


class Cleanup(carry.FailoverTests):
    def test_trial(self):
        rid, snap = 'r-000000000001', 's-0123456789ab'
        body = dict(machine='laptop', to='studio', src_folder='app', command='pytest', run_id=rid)
        work = dict(folder='snap:' + snap, snap_id=snap, excluded_secrets=[], ignored_files=[], included_ignored=[])
        calls = []
        reply = dict(ok=True, run_id=rid, snap_id=snap, done=False, state='running')

        def helper(machine, req):
            calls.append(req['verb'])
            if req['verb'] == 'cmd_run':
                raise OSError('lost acknowledgement')
            if req['verb'] == 'ws_drop':
                self.assertEqual(req['snap_id'], snap)
                self.assertEqual(calls.count('ws_drop'), 1)
                # A second poll observes completion before the drop reply returns.
                ws.poll_remote_run(rid)
            return dict(reply)

        self.app._call_fn = helper
        ws = carry.workspace_mod.Workspace(self.app, self.cfg_dir, carry.FakeHttpError)
        with patch.object(ws, 'transfer', return_value=work), self.assertRaises(OSError):
            ws.start_remote_run(body)
        ws = carry.workspace_mod.Workspace(self.app, self.cfg_dir, carry.FakeHttpError)
        self.assertTrue(ws.start_remote_run(body)['again'])
        self.assertTrue(ws.stop_remote_run(rid, dict(drop=True))['drop_pending'])
        reply.update(done=True, state='stopped', keep_work=True)
        self.assertTrue(ws.poll_remote_run(rid)['drop_pending'])
        self.assertNotIn('ws_drop', calls)
        reply.update(keep_work=False)
        self.assertTrue(ws.poll_remote_run(rid)['dropped'])
        self.assertTrue(ws.poll_remote_run(rid)['dropped'])
        self.assertEqual((calls.count('cmd_run'), calls.count('ws_drop')), (1, 1))


class Interrupted(setup.Choosing):
    def test_trial(self):
        for answered in range(self.N + 1):
            api = setup.FakeApi()
            self.run_step(api, 'c', *(['y'] * answered), KeyboardInterrupt)
            self.assertEqual(api.posts, [])
            # Someone changed the installation before setup opened again.
            api.raw['ai_chat_names'] = True
            reopened = setup.FakeApi(json.loads(json.dumps(api.raw)))
            self.run_step(reopened, '')
            self.assertEqual(reopened.on(), ['ai_chat_names'])
            self.run_step(reopened, 'o')
            self.assertEqual(reopened.on(), [])
