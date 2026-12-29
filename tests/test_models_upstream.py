"""Models always follow what upstream reports, for every agent: a model, family, id format or effort level that ships
after this code was written reaches the picker (GET /api/models) and is taken by a start (POST /api/new) with no
change here. Claude Code: its help and its own model catalog. Codex: its app-server model/list. Silk Compute: its API's
GET /models, with the account's model slots following it and a slot whose model is gone getting the closest one."""
import json, sys, threading, time, unittest
from pathlib import Path
from tempfile import mkdtemp
from tests.test_rpc import RpcBase, NOW
from tests import test_v2_live as v2, test_codex as tc
from tests.test_codex import CodexBase, FakeServer
from tests.test_silk import SilkBase, KEY
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server'))
import fleet, flags as flags_mod, models as models_mod, server  # noqa: E402
from tests.helpers import hub_says  # noqa: E402

# Claude Code's model catalog as it might look once a new family ("lyric") and a new effort level ("turbo") ship,
# and haiku is retired: in the shape ~/.claude/cache/model-catalog/<org>-cc.json has.
NEW_CATALOG = {'fetchedAt': 300, 'catalog': {'config': {
    'provider_alias_targets': {'lyric': {'default': 'claude-lyric-1'}, 'opus': {'default': 'claude-opus-6-1'},
                               'fable': {'default': 'claude-fable-6'}},
    'models': [
        {'id': 'claude-lyric-1', 'name': 'Lyric 1', 'section': 'main',
         'runtime': {'family': 'lyric', 'effort_levels': ['low', 'medium', 'high', 'turbo'], 'default_effort': 'turbo'}},
        {'id': 'claude-opus-6-1', 'name': 'Opus 6.1', 'section': 'main',
         'runtime': {'family': 'opus', 'effort_levels': ['low', 'medium', 'high', 'xhigh', 'max'], 'default_effort': 'high'}},
        {'id': 'claude-fable-6', 'name': 'Fable 6', 'section': 'main', 'runtime': {'family': 'fable'}},
        {'id': 'anthropic.lyric-1-preview:0', 'name': 'Lyric 1 Preview', 'section': 'overflow', 'runtime': {'family': 'lyric'}}]}}}


def write_catalog(cdir, doc=NEW_CATALOG):
    d = Path(cdir) / 'cache' / 'model-catalog'
    d.mkdir(parents=True, exist_ok=True)
    (d / 'org-cc.json').write_text(json.dumps(doc))


# ---------------------------------------------------------------- Claude Code
class ClaudeAgentTest(RpcBase):
    def setUp(self):
        super().setUp()
        self.sb.trigger_launcher = lambda: None
        exe = self.tmp / 'claude'
        exe.write_text('#!/bin/sh\n')
        self.sb._claude_exe = lambda: str(exe)
        self.sb.run_claude_cmd = lambda args, **kw: "  --model <model>  an alias ('fable' or 'opus')\n  --chrome  x\n  --fallback-model <models>  y\n" \
            if args == ['--help'] else ''

    def test_a_new_family_id_format_and_effort_are_reported_and_taken(self):
        write_catalog(self.cdir)
        cat = self.sb.model_catalog()
        self.assertEqual(cat['targets'], {'lyric': 'claude-lyric-1', 'opus': 'claude-opus-6-1', 'fable': 'claude-fable-6'})
        lyric = next(m for m in cat['models'] if m['id'] == 'claude-lyric-1')
        self.assertEqual((lyric['efforts'], lyric['default_effort']), (['low', 'medium', 'high', 'turbo'], 'turbo'))
        self.assertIn('anthropic.lyric-1-preview:0', [m['id'] for m in cat['models']])  # an id in another format
        for model in ('lyric', 'lyric[1m]', 'claude-lyric-1', 'anthropic.lyric-1-preview:0'):
            self.assertTrue(self.sb.model_ok(model), model)
        self.assertFalse(self.sb.model_ok('mythos'))  # nobody reported it
        self.assertFalse(self.sb.model_ok('lyric;rm'))
        self.assertTrue(self.sb.effort_ok('turbo'))
        self.assertFalse(self.sb.effort_ok('ludicrous'))
        r = self.sb.rpc({'verb': 'start', 'folder': 'proj', 'model': 'lyric', 'effort': 'turbo',
                         'flags': [['--fallback-model', 'claude-lyric-1,opus']]}, NOW, agents=[])
        self.assertTrue(r['ok'], r)
        self.assertFalse(self.sb.rpc({'verb': 'start', 'folder': 'proj', 'model': 'mythos'}, NOW, agents=[])['ok'])

    def test_family_and_default_effort_come_from_the_catalog(self):
        write_catalog(self.cdir)
        base = {'effort': 'high', 'per_model': {}, 'model': 'opus', 'perm': 'default'}
        self.assertEqual(self.sb.default_effort('claude-lyric-1', base), 'turbo')
        self.assertEqual(self.sb.default_effort('claude-lyric-1[1m]', base), 'turbo')
        self.assertEqual(self.sb.default_effort('lyric', base), 'turbo')  # an alias: what it points at
        now = self.sb.session_now({'model': 'claude-lyric-1'}, {}, base)
        self.assertEqual((now['model'], now['effort']), ('lyric', 'turbo'))
        self.assertEqual(self.sb.model_arg('claude-lyric-1', 'claude-lyric-1', 'opus'), 'claude-lyric-1')
        self.assertEqual(self.sb.model_arg('claude-lyric-1', None, 'opus'), 'lyric')
        # no catalog: the stand-in rule
        self.assertEqual(self.sb.catalog_default_effort('claude-opus-5-5', {}), None)


class ClaudeListTest(unittest.TestCase):
    def machines(self):
        cat = {'fetched': 300, 'targets': {'lyric': 'claude-lyric-1', 'opus': 'claude-opus-6-1', 'fable': 'claude-fable-6'},
               'models': [{'id': 'claude-lyric-1', 'name': 'Lyric 1', 'main': True, 'efforts': ['low', 'medium', 'high', 'turbo'],
                           'default_effort': 'turbo'},
                          {'id': 'claude-opus-6-1', 'name': 'Opus 6.1', 'main': True, 'efforts': ['low', 'medium', 'high', 'xhigh', 'max'],
                           'default_effort': 'high'},
                          {'id': 'claude-fable-6', 'name': 'Fable 6', 'main': True},
                          {'id': 'anthropic.lyric-1-preview:0', 'name': 'Lyric 1 Preview', 'family': 'lyric'}]}
        return [{'models': {'aliases': ['fable', 'opus'], 'allowed': None, 'catalog': cat},
                 'sessions': [{'model': 'claude-haiku-4-5-20251001'}]}]

    def test_the_picker_is_what_claude_code_reports(self):
        r = models_mod.view(self.machines())
        got = [(m['id'], m['label'], m['detail']) for m in r['models']]
        # the help's aliases, then the catalog's (lyric is new); haiku is no alias any more, only a chat ran on it
        self.assertEqual(got, [('fable', 'Fable', 'Fable 6'), ('opus', 'Opus', 'Opus 6.1'), ('lyric', 'Lyric', 'Lyric 1'),
                               ('claude-haiku-4-5', 'Haiku 4.5', '')])
        self.assertEqual((r['models'][2]['efforts'], r['models'][2]['default_effort']), (['low', 'medium', 'high', 'turbo'], 'turbo'))
        self.assertIn('anthropic.lyric-1-preview:0', [m['id'] for m in r['more']])
        self.assertEqual(r['efforts'], ['low', 'medium', 'high', 'xhigh', 'max', 'turbo'])
        names = models_mod.reported_names(self.machines())
        for m in ('lyric', 'lyric[1m]', 'claude-lyric-1', 'anthropic.lyric-1-preview:0'):
            self.assertTrue(flags_mod.model_ok(m, names), m)
        self.assertFalse(flags_mod.model_ok('mythos', names))

    def test_new_id_formats_read(self):
        for m, w in [('claude-lyric-1', 'Lyric 1'), ('claude-lyric-2-1-20270101-preview-x', 'Lyric 2.1'), ('lyric', 'Lyric')]:
            self.assertEqual(flags_mod.model_word(m), w, m)
            self.assertEqual(flags_mod.model_family(m), 'lyric', m)

    def test_other_flags_take_reported_models_and_levels(self):
        names = models_mod.reported_names(self.machines())
        efforts = models_mod.reported_efforts(self.machines())
        r = flags_mod.parse([['--effort', 'turbo']], '--model lyric --fallback-model claude-lyric-1,opus', names, efforts)
        self.assertEqual((r['model'], r['effort'], r['flags']), ('lyric', 'turbo', [['--fallback-model', 'claude-lyric-1,opus']]))
        for other in ('--model mythos', '--fallback-model mythos', '--effort ludicrous', '--fallback-model a,b,c,d,e'):
            with self.assertRaises(flags_mod.FlagError, msg=other):
                flags_mod.parse([], other, names, efforts)


class CatalogFake(v2.Fake):
    def __call__(self, target, req, timeout):
        out = super().__call__(target, req, timeout)
        if req['verb'] == 'list' and target == 'me@x':
            out['models'] = ClaudeListTest.machines(None)[0]['models']
        return out


class ClaudeServerTest(unittest.TestCase):
    def test_a_new_family_reaches_api_models_and_api_new(self):
        state, cfg = Path(mkdtemp()), Path(mkdtemp())
        (cfg / 'caps.json').write_text(json.dumps({'desk': True, 'tower': True}))
        app = server.App(fleet.Fleet(v2.MACH, CatalogFake(), clock=lambda: v2.NOW), state_dir=state, web_dir=state,
                         clock=lambda: v2.NOW, cfg_dir=cfg, retry_waits=(0, 0))
        app._refresh_soon = lambda *a, **k: None
        hub_says(app.feat.reaper)
        app.fleet.poll()
        r = app.get('/api/models')
        self.assertIn('lyric', [m['id'] for m in r['models']])
        self.assertIn('turbo', r['efforts'])
        for body in ({'model': 'lyric'}, {'model': 'lyric[1m]'}, {'model': 'anthropic.lyric-1-preview:0'},
                     {'model': 'claude-lyric-1', 'effort': 'turbo'}, {'other': '--fallback-model lyric'}):
            self.assertTrue(app.post('/api/new', dict({'machine': 'desk', 'folder': 'p'}, **body))['ok'], body)
        for body in ({'model': 'mythos'}, {'effort': 'ludicrous'}, {'other': '--fallback-model mythos'}):
            with self.assertRaises(server.HttpError, msg=body):
                app.post('/api/new', dict({'machine': 'desk', 'folder': 'p'}, **body))


# ---------------------------------------------------------------- Codex
MODEL_LIST_P1 = {'data': [
    {'id': 'gpt-7-codex', 'model': 'gpt-7-codex', 'displayName': 'GPT-7 Codex', 'description': 'Newest', 'hidden': False,
     'supportedReasoningEfforts': [{'reasoningEffort': 'low', 'description': ''}, {'reasoningEffort': 'medium', 'description': ''},
                                   {'reasoningEffort': 'ultra', 'description': 'A level that shipped later'}],
     'defaultReasoningEffort': 'medium', 'isDefault': True},
    {'id': 'internal', 'model': 'internal-1', 'displayName': 'Hidden', 'hidden': True,
     'supportedReasoningEfforts': [], 'defaultReasoningEffort': 'low', 'isDefault': False}], 'nextCursor': 'p2'}
MODEL_LIST_P2 = {'data': [
    {'id': 'oss', 'model': 'openai/gpt-oss-200b', 'displayName': 'gpt-oss 200b', 'hidden': False,
     'supportedReasoningEfforts': [{'reasoningEffort': 'high', 'description': ''}], 'defaultReasoningEffort': 'high',
     'isDefault': False}], 'nextCursor': None}


def model_list(params):
    return MODEL_LIST_P2 if (params or {}).get('cursor') == 'p2' else MODEL_LIST_P1


class CodexAgentTest(CodexBase):
    def test_short_model_pages_and_repeated_cursor(self):
        from unittest.mock import Mock
        server = Mock()
        server.call.side_effect = [{'data': [{'id': f'model-{i}'}], 'nextCursor': str(min(i, 4))} for i in range(6)]
        rows = self.sb.codex_model_list(server)
        self.assertEqual([r['id'] for r in rows], [f'model-{i}' for i in range(6)])
        self.assertEqual([call.args[1]['cursor'] for call in server.call.call_args_list], [None, '0', '1', '2', '3', '4'])

    def test_model_list_is_kept_reported_and_taken(self):
        self.add()
        FakeServer.answers.update({'account/read': {'account': {'type': 'chatgpt', 'planType': 'plus'}, 'requiresOpenaiAuth': True},
                                   'account/rateLimits/read': {'rateLimits': {}}, 'model/list': model_list})
        self.assertTrue(self.sb.models_due('personal', NOW))
        self.sb.refresh_account(NOW, account='personal')
        got = self.sb.codex_models('personal')
        self.assertEqual([m['id'] for m in got], ['gpt-7-codex', 'openai/gpt-oss-200b'])  # hidden left out, both pages
        self.assertEqual((got[0]['label'], got[0]['efforts'], got[0]['default_effort'], got[0]['default']),
                         ('GPT-7 Codex', ['low', 'medium', 'ultra'], 'medium', True))
        self.assertFalse(self.sb.models_due('personal', NOW + 60))
        self.assertTrue(self.sb.models_due('personal', NOW + self.sb.ENDPOINT_MODELS_TTL + 1))
        w = self.sb.account_wire(dict(self.sb.any_account('personal'), default=False), NOW)
        self.assertEqual([m['id'] for m in w['models']], ['gpt-7-codex', 'openai/gpt-oss-200b'])
        # a start takes what Codex listed, whatever it is called, and a level only Codex knows
        self.assertEqual(self.sb.codex_opts({'model': 'openai/gpt-oss-200b', 'effort': 'ultra'}, account='personal'),
                         {'model': 'openai/gpt-oss-200b', 'effort': 'ultra'})
        with self.assertRaises(ValueError):
            self.sb.codex_opts({'effort': 'ludicrous'}, account='personal')
        with self.assertRaises(ValueError):
            self.sb.codex_opts({'model': 'other/unlisted model'}, account='personal')

    def test_a_failed_list_keeps_the_last_one(self):
        self.add()
        self.sb.codex_models_put('personal', [{'id': 'gpt-6', 'label': 'GPT-6'}], NOW)
        FakeServer.answers.update({'account/read': {'account': {'type': 'chatgpt', 'planType': 'plus'}},
                                   'account/rateLimits/read': {'rateLimits': {}}, 'model/list': RuntimeError('old Codex')})
        self.sb.refresh_account(NOW + 10, account='personal')
        self.assertEqual([m['id'] for m in self.sb.codex_models('personal')], ['gpt-6'])


class CodexListMachines(tc.Machines):
    def __call__(self, target, req, timeout):
        out = super().__call__(target, req, timeout)
        if req['verb'] == 'list':
            for a in out['accounts']:
                if a['id'] == 'personal':
                    a['models'] = [{'id': 'gpt-7-codex', 'label': 'GPT-7 Codex', 'efforts': ['low', 'medium', 'ultra'],
                                    'default_effort': 'medium', 'default': True},
                                   {'id': 'openai/gpt-oss-200b', 'label': 'gpt-oss 200b', 'efforts': ['high']}]
        return out


class CodexServerTest(unittest.TestCase):
    def setUp(self):
        self.m, self.clock = CodexListMachines(), [tc.T0]
        self.cfg, self.state = Path(mkdtemp()), Path(mkdtemp())
        self.f = fleet.Fleet(tc.MACH, self.m, clock=lambda: self.clock[0])
        self.app = server.App(self.f, state_dir=self.state, web_dir=self.state, clock=lambda: self.clock[0], cfg_dir=self.cfg,
                              pusher=lambda *a: None)
        self.app._refresh_soon = lambda *a, **k: None
        self.f.poll()

    def wait_start(self):
        for _ in range(200):
            sent = [r for r in self.m.calls if r['verb'] == 'start']
            if sent:
                return sent[-1]
            threading.Event().wait(0.02)
        self.fail('no start went out')

    def test_model_picker_only_uses_the_selected_computer(self):
        snap = self.f.snapshot()
        snap['machines'].append({'name': 'elsewhere', 'accounts': [
            {'id': 'personal', 'agent': 'codex', 'models': [{'id': 'remote-only'}]}]})
        self.f.snapshot = lambda: snap
        for query in ({'account': ['personal']}, {'agent': ['codex']}):
            models = self.app.get('/api/models', dict(query, machine=['desk']))['models']
            self.assertEqual([m['id'] for m in models], ['gpt-7-codex', 'openai/gpt-oss-200b'])

    def test_codex_models_reach_api_models_and_api_new(self):
        r = self.app.get('/api/models', {'account': ['personal']})
        self.assertEqual(r['source'], 'codex')
        self.assertEqual([m['id'] for m in r['models']], ['gpt-7-codex', 'openai/gpt-oss-200b'])
        self.assertEqual((r['models'][0]['efforts'], r['models'][0]['default_effort']), (['low', 'medium', 'ultra'], 'medium'))
        self.assertEqual(r['efforts'], ['low', 'medium', 'ultra', 'high'])
        self.assertEqual([m['id'] for m in self.app.get('/api/models', {'agent': ['codex']})['models']],
                         ['gpt-7-codex', 'openai/gpt-oss-200b'])
        self.assertTrue(self.app.post('/api/new', {'machine': 'desk', 'folder': 'proj', 'account': 'personal',
                                                   'model': 'openai/gpt-oss-200b', 'codex': {'effort': 'ultra'}})['ok'])
        sent = self.wait_start()
        self.assertEqual(sent['codex'], {'model': 'openai/gpt-oss-200b', 'effort': 'ultra'})
        for body in ({'model': 'other/unlisted', 'codex': {}}, {'codex': {'effort': 'ludicrous'}}):
            with self.assertRaises(server.HttpError, msg=body):
                self.app.post('/api/new', dict({'machine': 'desk', 'folder': 'proj', 'account': 'personal'}, **body))


    def refused(self, **q):
        with self.assertRaises(server.HttpError, msg=q) as e:
            self.app.get('/api/models', {k: [v] for k, v in q.items()})
        self.assertEqual(e.exception.code, 404, q)

    def test_another_agents_account_never_gets_a_list(self):
        for q in ({'agent': 'codex', 'account': 'default'}, {'agent': 'claude', 'account': 'personal'},
                  {'agent': 'antigravity', 'account': 'personal'}, {'agent': 'gemini'}, {'agent': 'gemini', 'account': 'personal'},
                  {'agent': 'codex', 'account': 'nobody'}, {'account': 'nobody'}):
            self.refused(**q)

    def test_an_account_that_fits_still_gets_its_list(self):
        get = lambda **q: self.app.get('/api/models', {k: [v] for k, v in q.items()})
        self.assertEqual(get(agent='codex', account='personal')['account'], 'personal')
        for q in ({}, {'agent': 'claude'}, {'account': 'default'}, {'agent': 'claude', 'account': 'default'}):
            self.assertEqual(get(**q)['models'][0]['id'], get()['models'][0]['id'], q)
        for q in ({'agent': 'antigravity'}, {'agent': 'antigravity', 'account': 'antigravity'}):
            self.assertEqual(get(**q)['agent'], 'antigravity', q)

    def test_a_removed_account_is_refused(self):
        self.app.fleet.state['desk']['accounts'] = [a for a in self.app.fleet.state['desk']['accounts'] if a['id'] != 'personal']
        self.refused(account='personal')
        self.refused(agent='codex', account='personal')
        self.assertEqual(self.app.get('/api/models', {'agent': ['codex']})['models'], [])


# ---------------------------------------------------------------- Silk Compute
def listing(*ids):
    return {'object': 'list', 'data': [{'id': i, 'object': 'model', 'owned_by': 'silk'} for i in ids]}


class SilkFollowsModelsTest(SilkBase):
    def serve(self, body):
        def get(base, path, key, timeout=None, opener=None):
            self.gets.append((base, path))
            if key != KEY:
                return 401, None
            return (200, body) if path == '/models' else (404, None)
        self.sb.endpoint_get = get

    def test_slots_follow_models_and_a_gone_one_is_replaced(self):
        self.add_silk()
        self.save_key()
        # Silk ships a newer Kimi and retires the DeepSeek and Qwen the slots used; a new maker shows up too
        self.serve(listing('kimi-k3.2-pro-uncensored', 'kimi-k3.1-pro-uncensored', 'deepseek-v4.2-flash-0115-uncensored',
                           'glm-5.3-uncensored', 'qwen5-35b-a3b-uncensored', 'mistral-l4-uncensored'))
        notes = self.sb.endpoint_models_refresh('personal', now=NOW)
        ep = self.sb.account_get('personal')['endpoint']
        self.assertEqual(ep['models'], {'default': 'deepseek-v4.2-flash-0115-uncensored', 'fable': 'kimi-k3.2-pro-uncensored',
                                        'opus': 'kimi-k3.2-pro-uncensored', 'sonnet': 'deepseek-v4.2-flash-0115-uncensored',
                                        'haiku': 'qwen5-35b-a3b-uncensored', 'small_fast': 'qwen5-35b-a3b-uncensored'})
        self.assertEqual([p['model'] for p in ep['picker']][:2], ['kimi-k3.2-pro-uncensored', 'kimi-k3.1-pro-uncensored'])
        self.assertEqual(ep['picker'][-1]['label'], 'Mistral L4')
        self.assertTrue(any('Deepseek V4.1 Flash 1214 is no longer offered' in n and 'Deepseek V4.2 Flash 0115' in n for n in notes), notes)
        # the account's settings.json follows: Claude Code runs on the new slots
        env = self.settings()['env']
        self.assertEqual((env['ANTHROPIC_DEFAULT_MODEL'], env['ANTHROPIC_DEFAULT_OPUS_MODEL']),
                         ('deepseek-v4.2-flash-0115-uncensored', 'kimi-k3.2-pro-uncensored'))
        self.assertEqual(len(self.settings()['modelPicker']['options']), 6)
        w = self.sb.account_wire(self.sb.account_get('personal'), NOW + 60)
        self.assertIn('no longer offered', w['models_note'])
        self.assertNotIn('uncensored', w['models_note'].lower() + json.dumps([m['label'] for m in w['models']]).lower())
        self.assertIn('mistral-l4-uncensored', [m['id'] for m in w['models']])
        self.assertTrue(self.sb.model_ok('mistral-l4-uncensored', 'personal'))
        self.assertIsNone(self.sb.models_note('personal', NOW + 8 * 86400))  # said for a week

    def test_the_users_own_pick_stays_until_it_is_gone(self):
        self.add_silk()
        self.save_key()
        self.sb.account_set({'account': 'personal', 'endpoint': {'preset': 'silk', 'models': {'opus': 'glm-5.3-uncensored'}}}, NOW)
        ep = self.sb.account_get('personal')['endpoint']
        self.assertEqual((ep['models']['opus'], ep['pinned']), ('glm-5.3-uncensored', ['opus']))
        self.serve(listing('glm-5.3-uncensored', 'glm-5.4-uncensored', 'kimi-k3.1-pro-uncensored',
                           'deepseek-v4.1-flash-1214-uncensored', 'qwen4-35b-a3b-uncensored'))
        self.sb.endpoint_models_refresh('personal', now=NOW)
        self.assertEqual(self.sb.account_get('personal')['endpoint']['models']['opus'], 'glm-5.3-uncensored')  # kept as picked
        self.serve(listing('glm-5.4-uncensored', 'kimi-k3.1-pro-uncensored', 'deepseek-v4.1-flash-1214-uncensored',
                           'qwen4-35b-a3b-uncensored'))
        notes = self.sb.endpoint_models_refresh('personal', now=NOW + 10)
        self.assertEqual(self.sb.account_get('personal')['endpoint']['models']['opus'], 'glm-5.4-uncensored')  # gone: closest
        self.assertEqual(notes, ['GLM 5.3 is no longer offered, so Opus now uses GLM 5.4.'])
        # nothing moved: nothing is rewritten
        before = (self.silk_home() / 'settings.json').stat().st_mtime_ns
        time.sleep(0.01)
        self.assertEqual(self.sb.endpoint_models_refresh('personal', now=NOW + 20), [])
        self.assertEqual((self.silk_home() / 'settings.json').stat().st_mtime_ns, before)

    def test_closest_replacement(self):
        live = ['kimi-k3.1-pro-uncensored', 'deepseek-v5-pro-uncensored', 'deepseek-v5-flash-0301-uncensored', 'hy5-uncensored']
        self.assertEqual(self.sb.endpoint_closest('deepseek-v4.1-flash-1214-uncensored', live), 'deepseek-v5-flash-0301-uncensored')
        self.assertEqual(self.sb.endpoint_closest('hy4-uncensored', live), 'hy5-uncensored')
        self.assertEqual(self.sb.endpoint_closest('zzz-1', live), 'kimi-k3.1-pro-uncensored')  # nothing alike: the first listed
        self.assertIsNone(self.sb.endpoint_newer('kimi-k3.1-pro-uncensored', live))
        self.assertEqual(self.sb.endpoint_newer('hy4-uncensored', live), 'hy5-uncensored')

    def test_a_silk_model_added_upstream_reaches_the_picker_and_a_start(self):
        """Server side: what the machine reports for the account is the picker and the check, by id."""
        m = models_mod.account_view([{'accounts': [{'id': 'personal', 'metered': True,
                                                     'models': [{'id': 'mistral-l4-uncensored', 'label': 'Mistral L4'}]}]}],
                                    'personal')
        self.assertEqual([(r['id'], r['label']) for r in m['models']], [('mistral-l4-uncensored', 'Mistral L4')])


if __name__ == '__main__':
    unittest.main()
