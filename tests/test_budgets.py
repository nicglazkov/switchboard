"""Tests for scripts/check-budgets.py (#271) and the server/helper speedups (#267)."""
import importlib.util
import json
import os
import sys
import tempfile
import time
import unittest
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def load_budgets_module():
    spec = importlib.util.spec_from_file_location('check_budgets', ROOT / 'scripts' / 'check-budgets.py')
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


HERE = unittest.skipUnless((ROOT / 'scripts/check-budgets.py').exists(), 'the public copy does not have this script')


@HERE
class BudgetLogicTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_budgets_module()

    def test_private_commands_are_never_serialized(self):
        f = self.mod.sampler
        self.assertEqual(f.role('python3 "/private folder/sb.py" launcher secret'), 'launcher')
        self.assertEqual(f.role('"/private folder/Switchboard.exe" secret'), 'desktop')
        self.assertEqual(f.role('python3 -c "import sb; sys.exit(sb.main(sys.argv))" /tmp/sb.py mcp'), 'tools')
        self.assertIsNone(f.role('editor "python sb.py launcher"'))
        rows = [(12, 1, 'desktop', 'private', 2**20, 4, 8, 3), (13, 12, None, 'secret', 1, 1, 1, 1)]
        first, old = f.sample(rows, {}, {}, 0)
        now, _ = f.sample(rows, {}, {(12, 'private', 'desktop'): 3}, 10)
        self.assertEqual(now['desktop']['cpu_pct'], 10)
        self.assertEqual(now['desktop']['children'], 1)
        self.assertEqual(now['desktop']['rss_mib'], 1)
        self.assertIsNone(first['desktop']['cpu_pct'])
        self.assertNotIn('private', json.dumps(now))
        self.assertNotIn('secret', json.dumps(now))
        again, _ = f.sample(rows, {}, {(12, 'different', 'desktop'): 0}, 10)
        self.assertIsNone(again['desktop']['cpu_pct'])

    def test_cpu_requires_the_same_processes_and_monotonic_counters(self):
        sample = self.mod.sampler.sample
        old = {(1, 'born', 'desktop'): 3}
        for rows in ([], [(1, 0, 'desktop', 'born', 1, 2, 1, 1)]):
            self.assertIsNone(sample(rows, {}, old, 10)[0]['desktop']['cpu_pct'])

    def test_unknown_limit_cannot_silently_skip_a_check(self):
        with tempfile.TemporaryDirectory() as d:
            limits = Path(d) / 'limits.json'
            limits.write_text('{"helper_rest_cpu_percent": 1}', encoding='utf-8')
            with self.assertRaises(SystemExit):
                self.mod.main(['--limits', str(limits)])

    def test_release_requires_complete_current_samples_and_checks_peaks(self):
        mod = self.mod
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            report = dict(system='linux', build=42, measured={k: 0 for k in mod.DEFAULT_LIMITS})
            budget = folder / 'linux.json'
            budget.write_text(json.dumps(report))
            values = dict.fromkeys(mod.sampler.FIELDS, 1)
            for system in mod.POLICY['systems']:
                rows = [dict(system=system, build=42, seconds=t, parts={part: values.copy() for part in mod.sampler.PARTS})
                        for t in (0, 30, 60)]
                path = folder / (system + '.jsonl')
                path.write_text(''.join(json.dumps(row) + '\n' for row in rows))
            self.assertEqual(mod.evidence(folder, '42'), [])
            with self.assertRaises(ValueError):
                mod.evidence(folder, '43')
            rows[1]['parts']['desktop']['processes'] = 0.25
            path.write_text(''.join(json.dumps(row) + '\n' for row in rows))
            with self.assertRaises(ValueError):
                mod.evidence(folder, '42')
            rows[1]['parts']['desktop']['processes'] = 1
            rows[1]['parts']['desktop']['rss_mib'] = 100000
            path.write_text(''.join(json.dumps(row) + '\n' for row in rows))
            report['measured'].pop('server_start_ms')
            report['measured']['helper_rest_cpu_pct'] = float('nan')
            budget.write_text(json.dumps(report))
            self.assertEqual(len(mod.evidence(folder, '42')), 3)
            path.unlink()
            with self.assertRaises(OSError):
                mod.evidence(folder, '42')

    def test_stage_previous_is_atomic_repeatable_and_only_copies_samples(self):
        mod = self.mod
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            source = root / 'old'
            source.mkdir()
            (source / 'notes').write_text('unrelated')
            old_limits = [k for k in mod.DEFAULT_LIMITS if not k.startswith('helper_20_')]
            report = dict(system='linux', build=41, measured=dict.fromkeys(old_limits, 1))
            (source / 'linux.json').write_text(json.dumps(report))
            values = dict.fromkeys(mod.sampler.FIELDS, 1)
            for system in mod.POLICY['systems']:
                rows = [dict(system=system, build=41, seconds=t, parts={k: values for k in mod.sampler.PARTS})
                        for t in (0, 30, 60)]
                (source / (system + '.jsonl')).write_text(''.join(json.dumps(row) + '\n' for row in rows))
            with self.assertRaises(ValueError):
                mod.stage_previous(root, '41', source)
            self.assertFalse((root / 'previous').exists())
            for _ in range(2):
                mod.stage_previous(root, '42', source)
            self.assertFalse((root / 'previous/notes').exists())
            old = (root / 'previous/linux.json').read_bytes()
            report['measured']['server_start_ms'] = 2
            (source / 'linux.json').write_text(json.dumps(report))
            with self.assertRaises(ValueError):
                mod.stage_previous(root, '42', source)
            self.assertEqual(old, (root / 'previous/linux.json').read_bytes())
            peaks = {}
            mod.evidence(root / 'previous', '41', peaks, baseline=True)
            self.assertEqual(peaks['linux benchmark server_start_ms'], 1)

    def test_release_reports_missing_measurements_but_keeps_real_failures(self):
        from unittest.mock import patch
        mod = self.mod
        with tempfile.TemporaryDirectory() as td, patch.dict(os.environ, {'SB_BUDGET_DIR': td}):
            root = Path(td)
            (root / 'previous').mkdir()
            with patch('builtins.print') as out:
                self.assertEqual(mod.main(['--release', '42']), 1)
                self.assertIn('Not measured', str(out.call_args_list))
            values = {'processes': 1, 'rss_mib': None}
            row = dict(system='linux', build=42, seconds=0, parts={'desktop': values})
            sample = root / 'linux.jsonl'
            sample.write_text(json.dumps(row))
            report = dict(system='linux', build=42, measured={'server_start_ms': None})
            benchmark = root / 'linux.json'
            benchmark.write_text(json.dumps(report))
            with patch('builtins.print'):
                self.assertEqual(mod.main(['--release', '42']), 1)
                note = root / 'exception.json'
                args = ['--release', '42', '--exception', str(note)]
                for build, reason in [(41, 'another build'), (42, '  ')]:
                    note.write_text(json.dumps(dict(build=build, reason=reason)))
                    with self.assertRaises(SystemExit):
                        mod.main(args)
                note.write_text(json.dumps(dict(build=42, reason='The test machine is offline')))
                self.assertEqual(mod.main(args), 0)
                values['rss_mib'] = 100000
                sample.write_text(json.dumps(row))
                self.assertEqual(mod.main(args), 1)
                sample.unlink()
                report['measured']['server_start_ms'] = 100000
                benchmark.write_text(json.dumps(report))
                self.assertEqual(mod.main(args), 1)

    def test_release_compares_live_peaks(self):
        from unittest.mock import patch
        mod = self.mod
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / 'previous').mkdir()
            (root / 'previous/linux.json').write_text('{"build":41}')
            def sample(folder, build, peaks, *, baseline=False, notes=None):
                peaks['linux desktop rss_mib'] = int(build)
                return []
            with patch.object(mod, 'evidence', sample), patch('builtins.print') as out:
                self.assertEqual(mod.release_check(root, '42'), [])
                out.assert_called_once_with('linux desktop rss_mib peak grew by 1 since build 41.')

    def test_partial_mac_only_baseline_and_bad_rows_keep_real_overages(self):
        from unittest.mock import patch
        mod = self.mod
        with tempfile.TemporaryDirectory() as td, patch('builtins.print') as output:
            root = Path(td)
            (root / 'previous').mkdir()
            def sample(build, rss):
                return json.dumps(dict(build=build, system='mac', seconds=0,
                                       parts={'desktop': dict(processes=1, rss_mib=rss, files=False)}))
            (root / 'previous/mac.jsonl').write_text(sample(41, 10))
            (root / 'mac.jsonl').write_text(sample(43, 99999) + '\n{\n' + sample(42, 11))
            (root / 'linux.json').write_text('{"build":42,"system":"linux","measured":{"server_start_ms":false}}')
            self.assertEqual(mod.release_check(root, '42'), [])
            self.assertIn('mac desktop rss_mib peak grew by 1 since build 41.', str(output.call_args_list))
            (root / 'mac.jsonl').write_text(sample(42, 9999) + '\n{')
            (root / 'linux.json').write_text('{"build":42,"system":"linux","measured":{"server_start_ms":5001,"server_rest_rss_mb":"?"}}')
            self.assertEqual(len(mod.release_check(root, '42')), 2)

    def test_compare_versioned_downloads_without_live_samples(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as td, patch('builtins.print') as output:
            folder = Path(td)
            last = folder / 'published.json'
            old = folder / 'Switchboard-1.2.3.dmg'
            old.write_bytes(b'123')
            self.assertEqual(self.mod.release_check(None, '41', packages=folder, snapshot=last), [])
            old.unlink()
            (folder / 'Switchboard-1.2.4.dmg').write_bytes(b'12345')
            self.assertEqual(self.mod.release_check(None, '42', packages=folder, last=last), [])
            self.assertIn('download bytes Switchboard-VERSION.dmg grew by 2 since build 41.', str(output.call_args_list))
            self.assertEqual(self.mod.saved_peaks(last, '41'), (None, {}))
            self.assertEqual(json.loads(last.read_text())['build'], '41')

    def test_published_comparison_wins_over_an_older_staged_build(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as td, patch('builtins.print') as output, patch.dict(os.environ, {}, clear=True):
            root = Path(td)
            (root / 'previous').mkdir()
            (root / 'previous/linux.json').write_text('{"build":40,"system":"linux","measured":{"server_start_ms":5}}')
            (root / 'linux.json').write_text('{"build":42,"system":"linux","measured":{"server_start_ms":10}}')
            last = root / 'last.json'
            last.write_text('{"build":"41","peaks":{"linux benchmark server_start_ms":7}}')
            gaps = set()
            self.mod.release_check(root, '42', last=last, gaps=gaps)
            self.assertIn('Linux overnight run', gaps)
            self.assertIn('grew by 3 since build 41.', str(output.call_args_list))

    def test_review_asks_for_cleanup_and_limit_reasons(self):
        template = (ROOT / '.github/pull_request_template.md').read_text(encoding='utf-8').lower()
        for phrase in ('files', 'packages', 'background programs', 'when they go away', 'explain any increase'):
            self.assertIn(phrase, template)

    def test_page_recheck_compares_published_snapshot_and_overnight_counts(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as td, patch.dict(os.environ, {}, clear=True), patch('builtins.print') as out:
            root = Path(td)
            last = root / 'published-budget.json'
            package = root / 'Switchboard-mac.zip'
            for build, size in [('41', 2), ('42', 5)]:
                package.write_bytes(b'x' * size)
                policy = self.mod.POLICY
                measured = dict.fromkeys({**policy['synthetic'], **policy['systems']['linux']['synthetic']}, 0)
                measured.update(soak_elapsed_s=28800, soak_open_files=size, soak_programs=size)
                (root / 'linux.json').write_text(json.dumps(dict(build=build, system='linux', measured=measured)))
                parts = {k: dict.fromkeys(self.mod.sampler.FIELDS, 1) for k in self.mod.sampler.PARTS}
                for system in self.mod.POLICY['systems']:
                    rows = (dict(system=system, build=build, seconds=t, parts=parts) for t in (0, 30, 60))
                    (root / (system + '.jsonl')).write_text(''.join(json.dumps(row) + '\n' for row in rows))
                if build == '41':
                    self.assertEqual(self.mod.release_check(root, build, packages=root, snapshot=last), [])
            os.environ.update(SB_BUDGET_DIR=td, SB_BUDGET_LAST=str(last), SB_BUDGET_PACKAGES=td)
            self.assertEqual(self.mod.main(['--release', '42']), 0)
            for label in ('download bytes Switchboard-mac.zip', 'linux benchmark soak_open_files', 'linux benchmark soak_programs'):
                self.assertIn(label + ' grew by 3 since build 41.', str(out.call_args_list))

    def test_missing_folder_requires_a_build_specific_record(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as td, patch.dict(os.environ, {}, clear=True):
            note = Path(td) / 'note.json'
            args = ['--release', '42']
            self.assertEqual(self.mod.main(args), 1)
            note.write_text('{"build":"42","reason":"The lab was offline"}')
            os.environ['SB_BUDGET_EXCEPTION'] = str(note)
            self.assertEqual(self.mod.main(args), 0)

    def test_standalone_overnight_only_runs_the_fake_fleet(self):
        import runpy
        from unittest.mock import patch
        main = runpy.run_path(str(ROOT / 'scripts/overnight'))['main']
        for args, seconds in [(['--short'], 48), ([], 28800)]:
            with patch.object(sys, 'argv', ['overnight', *args]), patch.object(sys, 'platform', 'darwin'), \
                    patch.object(self.mod, 'measure_server', return_value=({},)) as fake, \
                    patch.object(runpy, 'run_path', return_value=vars(self.mod)):
                self.assertEqual(main(), 1)  # empty result cannot pass
                fake.assert_called_once_with(300, soak_seconds=seconds)
                fake.return_value = ({k: 0 for k in self.mod.DEFAULT_LIMITS if k.startswith('soak_')},)
                self.assertEqual(main(), 0)

    def test_soak_smoke_cycles_and_restores_all_machines(self):
        from unittest.mock import Mock, patch
        mod = self.mod
        now, chats = [0], []
        def request(port, path, n):
            if 'transcript' in path:
                chats.append(path)
            for flag, action in [('off-laptop', 'drop'), ('sleep-studio', 'sleep'), ('empty-studio', 'empty')]:
                if (ctrl / flag).exists():
                    (ctrl / ('saw-' + action)).touch()
        first = dict(rss=10, files=1, children=0, disk=1, cpu_seconds=1)
        last = dict(first, rss=75, children=1, files=202, cpu_seconds=2)
        with tempfile.TemporaryDirectory() as td, patch.object(mod, 'time_http', request), \
                patch.object(mod, 'open_files', side_effect=[4, 7]), \
                patch.object(mod, 'footprint', side_effect=[first, last]), patch.object(mod, 'time') as clock:
            ctrl = Path(td)
            clock.monotonic.side_effect = lambda: now[0]
            clock.sleep.side_effect = lambda seconds: now.__setitem__(0, now[0] + seconds)
            result = mod.soak_fleet(Mock(pid=1, **{'poll.return_value': None}), ctrl, 1234, 24)
            self.assertEqual(result['soak_cycles'], 4)
            self.assertEqual(result['soak_open_files_growth'], 3)
            self.assertEqual(result['soak_programs'], 2)
            self.assertEqual(len(set(chats)), 6)
            self.assertEqual(len(mod.check_limits(result)), 3)
            self.assertEqual(list(ctrl.iterdir()), [])

    def test_long_run_marks_keep_gaps_and_absent_parts_unknown(self):
        f = self.mod.sampler
        def line(seconds, chats=20):
            return json.dumps(dict(system='mac', arch='arm64', build=42, workload='hidden', chats=chats,
                                   seconds=seconds, parts={'desktop': dict.fromkeys(f.FIELDS, 1)}))
        points = f.checkpoints([line(0), line(3601), line(259200)])['checkpoints']
        self.assertEqual(points['hour']['seconds'], 3601)
        self.assertIsNone(points['day3']['parts']['helper'])
        self.assertIsNone(f.checkpoints([line(0), line(3700)])['checkpoints']['hour'])
        with self.assertRaises(ValueError):
            f.checkpoints([line(0), line(3600, 19)])

    def test_busy_cpu_is_not_idle_and_cpu_architectures_stay_separate(self):
        mod = self.mod
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            samples = [dict(build=42, system='mac', seconds=i, arch=arch, workload=mode, chats=20,
                            parts={'desktop': dict(processes=1, cpu_pct=99, rss_mib=20)})
                       for i, (arch, mode) in enumerate([('arm64', 'idle'), ('arm64', 'busy'), ('x86_64', 'hidden')])]
            (root / 'mac.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in samples))
            peaks = {}
            self.assertEqual(len(mod.evidence(root, '42', peaks, notes=set())), 1)
            self.assertIn('mac arm64 busy 20 chats desktop rss_mib', peaks)
            self.assertNotIn('mac arm64 busy 20 chats desktop cpu_pct', peaks)
            self.assertIn('mac x86_64 hidden 20 chats desktop cpu_pct', peaks)
            self.assertEqual(mod.sampler.role('python3 scripts/lab/fakefleet.py test'), 'server')
            for label in ('busy ', None, ['busy'], 3):  # a label nobody knows: a note, and memory still counts
                row = dict(samples[1], workload=label, parts={'desktop': dict(processes=1, cpu_pct=99, rss_mib=10 ** 6)})
                (root / 'mac.jsonl').write_text(json.dumps(dict(row, seconds=0)) + '\n' + json.dumps(row) + '\n')
                notes = set()
                failures = mod.evidence(root, '42', {}, notes=notes)
                self.assertIn('mac workload', notes)
                self.assertTrue(failures and all('rss_mib' in f for f in failures), failures)

    def test_disk_ignores_links(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            (folder / 'file').write_bytes(b'123')
            try:
                (folder / 'again').symlink_to(folder, target_is_directory=True)
            except OSError:
                pass
            self.assertEqual(self.mod.sampler.disk(folder), 3)

    def test_growth_and_new_resource_limits(self):
        self.assertEqual(self.mod.growth({'a': 12, 'b': 1, 'c': 3}, {'a': 9, 'b': 4}), {'a': 3})
        self.assertEqual(len(self.mod.check_limits({'server_start_ms': 5001, 'server_300_disk_mb': 129})), 2)
        with tempfile.TemporaryDirectory() as td:
            lim = Path(td) / 'limits.json'
            lim.write_text(json.dumps({'server_start_ms': None}), encoding='utf-8')
            with self.assertRaises(SystemExit) as caught:
                self.mod.main(['--limits', str(lim), '--skip-node'])
            self.assertEqual(caught.exception.code, 2)

    @unittest.skipIf(sys.platform == 'win32', 'the probe uses resource')
    def test_slow_cold_schedule_scans_are_not_charged_to_the_warm_list(self):
        from unittest.mock import patch
        run = self.mod.subprocess.check_output

        def slow(cmd, **kwargs):
            # A tiny positive allowance lets one new file through per normal poll.
            probe = cmd[-1].replace('import sb\n', 'import sb\nsb.SCHED_POLL_S = 1e-12\n')
            return run(cmd[:-1] + [probe], **kwargs)

        with tempfile.TemporaryDirectory() as td, patch.object(self.mod.subprocess, 'check_output', slow):
            home = Path(td)
            self.assertEqual(self.mod.measure_helper_list_child(home, self.mod.isolated_env(home), 20), (0, 0))

    def test_warm_list_budgets_require_zero_opens_and_starts(self):
        for metric in ('helper_20_transcript_reopens', 'helper_20_child_starts'):
            self.assertEqual(self.mod.DEFAULT_LIMITS[metric], 0)
            self.assertEqual(self.mod.check_limits({metric: 0}), [])
            self.assertIn(metric, self.mod.check_limits({metric: 1})[0])

    def test_parse_ps_time_formats(self):
        self.assertAlmostEqual(self.mod.parse_ps_time('0:00.25'), 0.25, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('12:34.50'), 754.5, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('1:02:03'), 3723.0, places=3)
        self.assertAlmostEqual(self.mod.parse_ps_time('2-01:00:05'), 2 * 86400 + 3605.0, places=3)

    def test_check_limits_passes_and_fails_with_clear_names(self):
        good = {k: v * 0.5 for k, v in self.mod.DEFAULT_LIMITS.items()}
        self.assertEqual(self.mod.check_limits(good), [])

        bad = dict(good)
        bad['server_300_rss_mb'] = self.mod.DEFAULT_LIMITS['server_300_rss_mb'] + 10.0
        bad['helper_300_list_ms'] = self.mod.DEFAULT_LIMITS['helper_300_list_ms'] + 5.0
        failures = self.mod.check_limits(bad)
        self.assertEqual(len(failures), 2)
        joined = '\n'.join(failures)
        self.assertIn('server_300_rss_mb', joined)
        self.assertIn('helper_300_list_ms', joined)

    def test_make_live_json_counts(self):
        d0 = self.mod.make_live_json(0)
        self.assertEqual(sum(len(m['sessions']) for m in d0['machines']), 0)
        d300 = self.mod.make_live_json(300)
        self.assertEqual(sum(len(m['sessions']) for m in d300['machines']), 300)
        names = [m['name'] for m in d300['machines']]
        self.assertEqual(names, ['studio', 'laptop', 'tower'])


class OptimizationEquivalenceTest(unittest.TestCase):
    def test_age_marking_preserves_shared_input_and_reuses_owned_rows(self):
        sys.path.insert(0, str(ROOT / 'server'))
        try:
            import fleet
            shared = {'status': 'idle', 'mtime': 1}
            owned = dict(shared)
            expected = fleet.mark_age(shared, 2)
            self.assertNotIn('stale', shared)
            self.assertIs(fleet.mark_age(owned, 2, owned=True), owned)
            self.assertEqual(owned, expected)
        finally:
            sys.path.pop(0)

    def test_threads_decorate_matches_follow_how_with_cached_graph(self):
        sys.path.insert(0, str(ROOT / 'server'))
        import features
        import fleet as fleet_mod
        import server as srv

        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            now = time.time()
            sids = [str(uuid.uuid5(uuid.NAMESPACE_DNS, f'chain-{i}')) for i in range(4)]
            sessions = []
            for i, sid in enumerate(sids):
                t = now - (3 - i) * 7200
                sessions.append({
                    'sid': sid,
                    'title': 'Database schema cleanup plan',
                    'folder': 'repo-db',
                    'cwd': '/tmp/repo-db',
                    'ctx': 80000,
                    'cold': i < 3,
                    'mtime': t,
                    'active': t,
                    'started': t - 1800,
                    'kind': 'background',
                    'status': 'idle',
                    'state': 'idle',
                    'model': 'claude-opus-4-6',
                    'agent': 'claude',
                })
            machines = [{'name': 'studio', 'label': 'Studio', 'root': 'Desktop/Claude', 'target': 'fake@studio'}]
            fl = fleet_mod.Fleet(machines, lambda t, r, timeout=15: {'ok': True, 'sessions': list(sessions), 'replaced': [], 'now': now})
            state, cfg = td / 'state', td / 'cfg'
            state.mkdir()
            cfg.mkdir()
            app = srv.App(fl, state, ROOT / 'server' / 'web', cfg_dir=cfg, server_cfg=srv.ServerConfig(cfg, state, port=0))
            fl.poll()
            app.feat.threads.record(f'studio/{sids[1]}', f'studio/{sids[0]}', 'fresh')
            app.feat.threads.record(f'studio/{sids[2]}', f'studio/{sids[1]}', 'resume')

            snap = app.sessions()
            m = snap['machines'][0]
            self.assertEqual(len(m['sessions']), 1)
            self.assertEqual(m['sessions'][0]['sid'], sids[3])
            chats, parents, _, _ = app.feat.threads.graph()
            by_sid = {r['sid']: r for r in m['replaced']}
            self.assertEqual(set(by_sid.keys()), {sids[0], sids[1], sids[2]})
            for sid in (sids[0], sids[1], sids[2]):
                expected = features.follow_how(parents, f'studio/{sid}', chats) or 'same-topic'
                self.assertEqual(by_sid[sid]['how'], expected)

    def test_helper_paths_recreates_removed_dir_and_switches_home(self):
        sys.path.insert(0, str(ROOT / 'agent'))
        import sb

        orig_home = sb.SB_HOME
        try:
            with tempfile.TemporaryDirectory() as td1, tempfile.TemporaryDirectory() as td2:
                sb.SB_HOME = Path(td1) / 'sb'
                p1 = sb.paths()
                self.assertTrue(p1['state'].is_dir())
                p1['state'].rmdir()
                p1_again = sb.paths()
                self.assertTrue(p1_again['state'].is_dir())

                sb.SB_HOME = Path(td2) / 'sb'
                p2 = sb.paths()
                self.assertTrue(p2['state'].is_dir())
                self.assertNotEqual(p1['state'], p2['state'])
        finally:
            sb.SB_HOME = orig_home

    @HERE
    def test_cli_fails_when_limit_exceeded(self):
        mod = load_budgets_module()
        if sys.platform == 'win32':
            # proc_stats uses /proc or POSIX ps. Exercise the CLI with a known overage.
            mod.run_all = lambda **kw: dict(mod.DEFAULT_LIMITS, server_300_rss_mb=1.0)
        with tempfile.TemporaryDirectory() as td:
            lim = Path(td) / 'tight.json'
            lim.write_text(json.dumps({'server_300_rss_mb': 0.1}), encoding='utf-8')
            rc = mod.main(['--skip-node', '--idle-seconds', '0.5', '--limits', str(lim), '--json'])
            self.assertEqual(rc, 1)


if __name__ == '__main__':
    unittest.main()
