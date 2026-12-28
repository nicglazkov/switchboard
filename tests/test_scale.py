"""Scale test (#212): 1,000 computers and 10,000 chats on 127.0.0.1 using stand-ins.

Measures wall time, CPU time, memory (tracemalloc), and response bytes at 30, 300,
1,000, and 10,000 chats for board data (/api/sessions), list (/api/browse, /api/machines),
and search (/api/browse?q=..., /api/chats?q=...), asserting each stays under 1.0 s at
1,000 computers and 10,000 chats.
"""
import gzip, http.client, json, sys, tempfile, threading, time, tracemalloc, unittest
from pathlib import Path

SERVER = Path(__file__).resolve().parents[1] / 'server'
if not all((SERVER / f).is_file() for f in ('server.py', 'fleet.py')):
    raise unittest.SkipTest('Server sources are missing')
sys.path.insert(0, str(SERVER))
import fleet, server  # noqa: E402

TARGET_S = 1.0
# Per request CPU seconds and compressed KiB, then peak traced MiB for the whole tier.
BUDGETS = {30: (0.25, 128, 16), 300: (0.4, 512, 40),
           1000: (0.75, 2048, 96), 10000: (1.5, 12288, 512)}
TIERS = (
    (3, 30),
    (30, 300),
    (100, 1000),
    (1000, 10000),
)


def _make_fleet_data(n_machines, n_chats, now=1791782400.0):
    """Build synthetic machine list and per-machine session lists without touching real computers."""
    machines = [
        {'name': f'm{i:04d}', 'label': f'Host {i:04d}', 'target': f'me@h{i:04d}'}
        for i in range(n_machines)
    ]
    per = {m['name']: [] for m in machines}
    statuses = ('idle', 'busy', 'waiting', 'stopped')
    topics = ('Fix payment retries', 'Update cache limits', 'Review parser rules', 'Check deploy logs')
    folders = ('checkout', 'web-ui', 'worker', 'docs')
    for c in range(n_chats):
        mi = c % n_machines
        mname = f'm{mi:04d}'
        sid = f'{c:08x}-{mi:04x}-4000-8000-{c:012x}'
        st = statuses[c % len(statuses)]
        topic = topics[c % len(topics)]
        folder = folders[c % len(folders)]
        per[mname].append({
            'sid': sid,
            'name': f'{topic} #{c}',
            'title': f'{topic} #{c}',
            'folder': folder,
            'project': folder,
            'cwd': f'/srv/work/{folder}',
            'status': st,
            'state': st,
            'alive': st != 'stopped',
            'agent': 'claude' if c % 3 else 'codex',
            'account': 'default',
            'model': 'claude-opus-4-6' if c % 3 else 'gpt-5.4',
            'ctx': 8000 + (c % 50) * 1000,
            'mtime': now - (c % 7200),
            'active': now - (c % 7200),
            'started': now - 7200 - (c % 3600),
            'first_prompt': f'{topic} on {folder} batch {c}',
            'last_prompt': f'Verify step {c % 10} for {folder}',
        })
    return machines, per


def _http_get(port, path, use_gzip=True):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=30)
    hdrs = {'Accept-Encoding': 'gzip'} if use_gzip else {}
    t0 = time.perf_counter()
    c0 = time.process_time()
    conn.request('GET', path, headers=hdrs)
    resp = conn.getresponse()
    raw = resp.read()
    wall = time.perf_counter() - t0
    cpu = time.process_time() - c0
    enc = resp.getheader('Content-Encoding')
    status = resp.status
    conn.close()
    body = gzip.decompress(raw) if enc == 'gzip' else raw
    return status, wall, cpu, len(raw), len(body), json.loads(body)


def _setup_app(n_machines, n_chats, tmp):
    now = 1791782400.0
    machines, per = _make_fleet_data(n_machines, n_chats, now=now)
    state_dir, cfg_dir = tmp / 'state', tmp / 'cfg'
    state_dir.mkdir()
    cfg_dir.mkdir()

    def rpc(target, req, timeout):
        return {'ok': True, 'sessions': []}

    fl = fleet.Fleet(machines, rpc)
    app = server.App(fl, state_dir=state_dir, web_dir=state_dir, sleep=lambda s: None,
                     poll_every=0, retry_waits=(0, 0), cfg_dir=cfg_dir, clock=lambda: now)
    app.feat.reaper.opened = lambda: set()  # The stand-in fleet has no real hub or open terminals.
    # Seed fleet state directly from stand-in data (no real SSH/node calls) and populate browse/threads indexes.
    with fl.lock:
        for m in machines:
            n = m['name']
            fl.state[n] = {
                'online': True,
                'updated': now - 2.0,
                'sessions': per[n],
                'os': 'linux',
                'features': ['flags', 'places', 'browse'],
                'accounts': [{'id': 'default', 'name': 'Default', 'agent': 'claude', 'installed': True, 'signed_in': True}],
                'replaced': [],
            }
    # Populate browse index directly as stand-ins would return from browse RPC.
    with app.feat.browse.lock:
        for m in machines:
            n = m['name']
            rows = {}
            for s in per[n]:
                rows[s['sid']] = {
                    'sid': s['sid'],
                    'title': s['name'],
                    'folder': s['folder'],
                    'cwd': s['cwd'],
                    'model': s['model'],
                    'ctx': s['ctx'],
                    'size': 1024,
                    'last': s['active'],
                    'mtime': s['mtime'],
                    'started': s['started'],
                    'state': s['state'],
                    'status': s['status'],
                    'agent': s['agent'],
                    'account': s['account'],
                    'first_prompt': s['first_prompt'],
                    'last_prompt': s['last_prompt'],
                }
            app.feat.browse.idx[n] = {'at': now, 'rows': rows, 'error': None, 'partial': False}
    app.feat.threads.observe(app.fleet.snapshot()['machines'])
    # Prevent background refresh_all from spawning 1,000 threads during the read benchmark.
    app.feat.browse.refresh_all = lambda *a, **kw: None
    return app


def _run_server(app):
    srv = server.make_server('127.0.0.1', 0, app)
    port = srv.server_address[1]
    t = threading.Thread(target=srv.serve_forever, kwargs={'poll_interval': 0.05}, daemon=True)
    t.start()
    return srv, port


class ScaleTest(unittest.TestCase):
    def test_offline_picker_compares_full_and_both_pages(self):
        import runpy
        script = SERVER.parent / 'scripts' / 'lab' / 'account-scale.py'
        if not script.is_file():
            self.skipTest('The private lab is absent from this export')
        previous = sys.path[:]
        try:
            lab = runpy.run_path(str(script))
            result = lab['sample'](2, 4)
            memory = lab['footprint'](40)
            self.assertGreaterEqual(memory['peak_bytes'], memory['live_bytes'])
            self.assertGreater(memory['live_bytes'], memory['retained_bytes'])
        finally:
            sys.path[:] = previous
        for key in ('before', 'after', 'first_page', 'machine_page'):
            self.assertGreater(result[key]['peak_bytes'], 0)

    def test_offline_search_checks_common_rare_and_empty_pages(self):
        import subprocess
        script = SERVER.parent / 'scripts' / 'lab' / 'search-scale.py'
        if not script.is_file() or not (SERVER.parent / 'agent' / 'sb.py').is_file():
            self.skipTest('The search lab needs the helper source')
        code = "import runpy, sys; runpy.run_path(sys.argv[1])['measure'](sys.argv[2], 41)"
        with tempfile.TemporaryDirectory() as home:
            output = subprocess.check_output([sys.executable, '-B', '-c', code, str(script), home],
                                             text=True, timeout=30)
        rows = [json.loads(line) for line in output.splitlines()]
        self.assertEqual([(r['query'], r['run']) for r in rows],
                         [(q, n) for q in ('common', 'rare', 'absent') for n in (1, 2)])

    def test_picker_pages_and_legacy_lists_at_fixed_fleet_and_chat_counts(self):
        # Vary one dimension at a time. Time separately from allocation tracing.
        for computers, chats in ((3, 30), (3, 10000), (1000, 10000)):
            with tempfile.TemporaryDirectory(prefix='sb-picker-') as folder:
                app = _setup_app(computers, chats, Path(folder))
                srv, port = _run_server(app)
                try:
                    for endpoint in ('accounts', 'machines'):
                        for paged in (False, True):
                            path = '/api/' + endpoint + ('?limit=50' if paged else '')
                            status, wall, cpu, wire, _, result = _http_get(port, path)
                            self.assertEqual(status, 200)
                            key = 'rows' if paged and endpoint == 'accounts' else 'machines'
                            self.assertEqual(len(result[key]), min(50, computers) if paged else computers)
                            tracemalloc.start()
                            try:
                                _http_get(port, path)
                                _, peak = tracemalloc.get_traced_memory()
                            finally:
                                tracemalloc.stop()
                            print(f'{computers=} {chats=} {path} {wall=} {cpu=} {wire=} {peak=}', flush=True)
                            if paged:
                                self.assertLess(wall, TARGET_S, path)
                                self.assertLess(cpu, BUDGETS[30][0], path)
                                self.assertLess(wire, BUDGETS[30][1] * 1024, path)
                                self.assertLess(peak, BUDGETS[30][2] * 1024**2, path)
                finally:
                    srv.shutdown()
                    srv.server_close()


    def test_scale_tiers_and_1000_computers_10000_chats_under_one_second(self):
        try:
            report = []
            for n_mach, n_chats in TIERS:
                folder = tempfile.TemporaryDirectory(prefix='sb-scale-')
                self.addCleanup(folder.cleanup)
                app = _setup_app(n_mach, n_chats, Path(folder.name))
                srv, port = _run_server(app)
                try:
                    st_b, w_board, c_board, wire_b, raw_b, board_json = _http_get(port, '/api/sessions')
                    st_l, w_list, c_list, wire_l, raw_l, list_json = _http_get(port, '/api/browse?limit=50')
                    st_s, w_search, c_search, wire_s, raw_s, search_json = _http_get(port, '/api/browse?q=payment&limit=50')
                    st_c, w_chats, c_chats, wire_c, raw_c, chats_json = _http_get(port, '/api/chats?q=payment')
                    st_m, w_machines, c_machines, wire_m, _, machines_json = _http_get(port, '/api/machines')
                    st_a, w_accounts, c_accounts, wire_a, _, accounts = _http_get(port, '/api/accounts')
                    tracemalloc.start()
                    try:
                        _http_get(port, '/api/accounts')
                        _, accounts_peak = tracemalloc.get_traced_memory()
                    finally:
                        tracemalloc.stop()
                    tracemalloc.start()  # after the clock: following every allocation makes the same request twice as slow
                    for path in ('/api/machines', '/api/sessions', '/api/browse?limit=50', '/api/browse?q=payment&limit=50', '/api/chats?q=payment'):
                        _http_get(port, path)
                    cur_mem, peak_mem = tracemalloc.get_traced_memory()
                    tracemalloc.stop()
                finally:
                    srv.shutdown()
                    srv.server_close()

                self.assertEqual((st_b, st_l, st_s, st_c), (200, 200, 200, 200))
                self.assertEqual(st_a, 200)
                self.assertEqual(len(accounts['machines']), n_mach)
                self.assertEqual(len(accounts['accounts']), 1)
                self.assertTrue(all('sessions' not in m for m in app.fleet.account_snapshot()))
                self.assertEqual(st_m, 200)
                self.assertEqual(len(machines_json['machines']), n_mach)
                self.assertEqual(len(board_json['machines']), n_mach)
                self.assertEqual(list_json['total'], n_chats)
                self.assertGreater(search_json['total'], 0)
                self.assertGreater(len(chats_json['chats']), 0)

                cpu, kib, mib = BUDGETS[n_chats]
                for endpoint, wall, used, wire in (
                        ('accounts', w_accounts, c_accounts, wire_a),
                        ('machines', w_machines, c_machines, wire_m),
                        ('board', w_board, c_board, wire_b), ('list', w_list, c_list, wire_l),
                        ('search', w_search, c_search, wire_s), ('chats_q', w_chats, c_chats, wire_c)):
                    print(f'{n_chats} chats {endpoint}: wall={wall:.4f}s cpu={used:.4f}s wire={wire}B '
                          f'tier peak={peak_mem}B', flush=True)
                    for metric, value, limit in (('wall seconds', wall, TARGET_S), ('CPU seconds', used, cpu),
                                                 ('wire bytes', wire, kib * 1024)):
                        self.assertLess(value, limit, f'{n_chats} chats, {endpoint}, {metric}: {value} >= {limit}')
                self.assertLess(peak_mem, mib * 1024**2, f'{n_chats} chats, peak memory exceeds {mib} MiB')
                row = {
                    'machines': n_mach,
                    'chats': n_chats,
                    'board_s': round(w_board, 4),
                    'board_cpu_s': round(c_board, 4),
                    'board_kb': round(wire_b / 1024.0, 1),
                    'list_s': round(w_list, 4),
                    'list_cpu_s': round(c_list, 4),
                    'list_kb': round(wire_l / 1024.0, 1),
                    'search_s': round(w_search, 4),
                    'search_cpu_s': round(c_search, 4),
                    'search_kb': round(wire_s / 1024.0, 1),
                    'chats_q_cpu_s': round(c_chats, 4),
                    'chats_q_kb': round(wire_c / 1024.0, 1),
                    'chats_q_s': round(w_chats, 4),
                    'mem_mb': round(cur_mem / (1024.0 * 1024.0), 1),
                    'peak_mb': round(peak_mem / (1024.0 * 1024.0), 1),
                }
                row.update(machines_s=w_machines, machines_cpu_s=c_machines, machines_bytes=wire_m)
                row.update(accounts_s=w_accounts, accounts_cpu_s=c_accounts, accounts_bytes=wire_a,
                           accounts_peak_bytes=accounts_peak)
                self.assertLess(accounts_peak, mib * 1024**2)
                report.append(row)
                print(
                    f"scale {n_mach:4d}m/{n_chats:5d}c: "
                    f"board={row['board_s']:.3f}s ({row['board_kb']}KB) "
                    f"list={row['list_s']:.3f}s ({row['list_kb']}KB) "
                    f"search={row['search_s']:.3f}s ({row['search_kb']}KB) "
                    f"chats_q={row['chats_q_s']:.3f}s "
                    f"mem={row['mem_mb']}MB peak={row['peak_mb']}MB",
                    flush=True,
                )

            self.assertEqual([r['chats'] for r in report], [30, 300, 1000, 10000])
        finally:
            tracemalloc.stop()


if __name__ == '__main__':
    unittest.main()
