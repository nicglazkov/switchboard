#!/usr/bin/env python3
"""First-run setup for a Switchboard server: the address your devices use, your machines, and each machine's
Claude folder. Run it on the server machine after install-server (`switchboard setup`); run it again any time.

  setup.py                        ask, step by step
  setup.py --address 10.0.0.5     use this address (skips the first question)
  setup.py --code                 print a code and the lines that link a machine, then stop
  setup.py --ssh studio=me@host   add a machine reached over ssh
  setup.py --root studio=~/Code   set a machine's Claude folder
  setup.py --ssh-key              print the key a machine added over ssh lets in
  setup.py --options              list the optional settings, and which are on
  setup.py --set ai_chat_names=on turn an optional setting on or off (again for each one)
  setup.py --yes                  take the suggested answer everywhere and ask nothing

It talks only to the server on this machine (http://127.0.0.1:8130, or the port in ports.json) and writes ~/.config/switchboard/server.json.
Python 3.9 or newer, nothing to install.
"""
import argparse, http.client, json, os, re, shutil, socket, subprocess, sys, time, urllib.error, urllib.request
from pathlib import Path


def _server_folder(file):
    """The server's own code: beside this file's folder in an installed copy, at the top of the repo or the kit."""
    here = Path(__file__).resolve().parent
    return next((str(d) for d in (here.parent / 'server', here.parents[1] / 'server') if (d / file).is_file()), None)


def _ports():
    """The server's own ports.py. A server on other ports has them in ports.json, or in the environment."""
    folder = _server_folder('ports.py')
    if folder is None:
        raise SystemExit('setup: the server\'s files are not here. Install the server again.')
    sys.path.insert(0, folder)
    try:
        import ports
    finally:
        sys.path.remove(folder)
    return ports


ports = _ports()
PORT, DOWNLOADS_PORT, HUB_PORT = ports.read()
LOCAL = f'http://127.0.0.1:{PORT}'
CFG = Path(os.environ.get('SWITCHBOARD_CONFIG_DIR') or Path.home() / '.config' / 'switchboard')
KEY = Path.home() / '.ssh' / 'switchboard_ed25519'
NAME_RE = re.compile(r'[a-z0-9]{1,32}')
IS_WIN = os.name == 'nt'


# ---------------------------------------------------------------- addresses
def _is_ip(s):
    try:
        socket.inet_pton(socket.AF_INET6 if ':' in s else socket.AF_INET, s)
        return True
    except (OSError, ValueError):
        return False


def _run(argv, timeout=4):
    try:
        return subprocess.run(argv, capture_output=True, text=True, timeout=timeout).stdout
    except (OSError, subprocess.SubprocessError):
        return ''


def _lookup():
    """The server's own address lookup (server/addresses.py), beside this file's folder in an installed copy and at
    the top of the repo or the kit."""
    here = Path(__file__).resolve().parent
    for d in (here.parent / 'server', here.parents[1] / 'server'):
        if (d / 'addresses.py').is_file() and str(d) not in sys.path:
            sys.path.append(str(d))
    import addresses
    return addresses.Addresses(PORT)


def lan_ip():
    """The address this machine uses on its network, never a VPN's."""
    return _lookup().home_ip()


def tailscale():
    """(ips, MagicDNS name) when Tailscale is running here."""
    try:
        d = json.loads(_lookup().tailscale_status() or '{}')
    except ValueError:
        return [], None
    me = d.get('Self') or {}
    ips = [x for x in me.get('TailscaleIPs') or [] if isinstance(x, str) and _is_ip(x) and '.' in x]
    dns = (me.get('DNSName') or '').rstrip('.') or None
    return ips, dns


def candidates(lan=lan_ip, ts=tailscale, hostname=socket.gethostname, mac=sys.platform == 'darwin'):
    """Addresses other devices could use for this server, best first, each with why: [(address, note)]."""
    out = []
    add = lambda a, note: a and a not in [x for x, _ in out] and out.append((a, note))
    ip = lan()
    add(ip, 'this computer on your network')
    ips, dns = ts()
    add(dns, 'Tailscale name (works away from home)')
    for x in ips:
        add(x, 'Tailscale address')
    host = (hostname() or '').split('.')[0].lower()
    if host and host != 'localhost':
        add(f'{host}.local' if mac else host, 'this computer\'s name')
    return out


def _host(address):
    return f'[{address}]' if ':' in address else address


def server_json(address, others, old=None, port=PORT):
    """server.json for the chosen address: it comes first (what the apps and the machines are told), the others are
    accepted too. Every other setting stays as it is, also one this does not know: "keys", "peers" and "allow" say who
    gets in, and a file without them lets in more."""
    old = old if isinstance(old, dict) else {}
    listed = lambda k: [x for x in old[k] if isinstance(x, str)] if isinstance(old.get(k), list) else []
    hosts = [address] + [h for h in others if h != address]
    hosts += [h for h in listed('hosts') if h not in hosts]
    origins = [f'http://{_host(h)}:{port}' for h in hosts]
    origins += [o for o in listed('origins') if o not in origins]
    return dict(old, bind=old.get('bind') or ['0.0.0.0'], hosts=hosts, origins=origins)


def server_modules():
    """(durable, keys): the server's own code for reading and writing server.json. It is beside this file's folder
    where the server is installed, and one folder further up in a copy of the repository."""
    folder = _server_folder('durable.py')
    if folder is None:
        raise SystemExit('setup: the server\'s files are not here. Install the server again.')
    sys.path.insert(0, folder)
    try:
        import durable
        import keys
    finally:
        sys.path.remove(folder)
    return durable, keys


def keys_only():
    """Whether other devices reach this server with a key only, so that no address works for them."""
    _, keys = server_modules()
    return keys.read_mode(CFG / 'server.json') == keys.ONLY


def save_address(address, others, ask):
    """Write the address into server.json. True when that changed the file."""
    durable, _ = server_modules()
    path = CFG / 'server.json'
    old, status = durable.load(path, None, dict)
    if status == durable.BROKEN:
        # What it said about who gets in is lost, and the server answers this computer only. A new file opens it.
        if ask.yes or not ask.yes_no('server.json could not be read, so the server answers this computer only. Write a new '
                                     'one? Devices on your network can then reach it without a key.', False):
            raise SystemExit('setup: server.json could not be read and has no good copy. Nothing was changed.\n'
                             f'Put a good server.json back in {CFG}, or run setup without --yes to write a new one.')
    new = server_json(address, others, old)
    if new == old:
        return False
    CFG.mkdir(parents=True, exist_ok=True)
    # (fresh: the copy beside it is of the new file, as when the server changes "keys")
    durable.put(path, json.dumps(new, indent=1), fresh=True, force=True)
    return True


def valid_address(a):
    a = (a or '').strip()
    return bool(a) and len(a) <= 253 and (_is_ip(a) or re.fullmatch(r'[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?', a) is not None)


# ---------------------------------------------------------------- the server's API
class Api:
    def __init__(self, base=LOCAL, host=None):
        self.base, self.host = base.rstrip('/'), host

    def call(self, method, path, body=None, timeout=15):
        h = {'X-Switchboard': '1', 'Content-Type': 'application/json'}
        if self.host:  # the address devices use: pairing answers with it
            h['Host'] = f'{_host(self.host)}:{PORT}'
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.base + path, data=data, method=method, headers=h)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                reply = json.loads(r.read())
                if not isinstance(reply, dict):
                    raise RuntimeError('the server returned an unexpected reply')
                if path == '/api/setup/options':
                    rows = reply.get('options')
                    if (not isinstance(rows, list) or not rows or reply.get('ok') is False
                            or any(not isinstance(row, dict) or not isinstance(row.get('on'), bool)
                                   or not all(isinstance(row.get(k), str) for k in ('key', 'label', 'where', 'does', 'sends', 'usage'))
                                   for row in rows)):
                        raise RuntimeError('the server did not return the settings')
                return reply
        except (ValueError, http.client.HTTPException) as e:
            raise RuntimeError('could not read the server reply') from e
        except urllib.error.HTTPError as e:
            try:
                msg = json.loads(e.read() or b'{}').get('error')
            except (ValueError, AttributeError, OSError, http.client.HTTPException):
                msg = None
            raise RuntimeError(msg or f'the server answered {e.code}')
        except (urllib.error.URLError, OSError) as e:
            raise RuntimeError(f'the server on this computer is not answering ({getattr(e, "reason", e)})')

    def machines(self):
        return self.call('GET', '/api/machines').get('machines') or []

    def wait_up(self, seconds=30):
        end = time.time() + seconds
        while True:
            try:
                return self.call('GET', '/api/summary', timeout=3)
            except RuntimeError:
                if time.time() > end:
                    raise
                time.sleep(1)


def restart_server():
    """Restart the server so it reads server.json again."""
    if IS_WIN:
        base = os.environ.get('SWITCHBOARD_BASE')  # a second server beside the real one
        ctl = (Path(base) if base else Path(os.environ.get('LOCALAPPDATA') or Path.home() / 'AppData' / 'Local') / 'Switchboard') / 'switchboard.ps1'
        argv = ['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(ctl), 'restart']
    else:
        installed = Path.home() / '.local' / 'bin' / 'switchboard'
        ctl = str(installed) if installed.is_file() else shutil.which('switchboard') or str(installed)
        argv = [ctl, 'restart']
    # A failed restart can leave the old process answering the health check.
    try:
        subprocess.run(argv, capture_output=True, check=True, timeout=60)
    except (OSError, subprocess.SubprocessError) as e:
        raise RuntimeError(f'The address was saved but the restart was not confirmed. To restart, run {controller()} restart') from e


# ---------------------------------------------------------------- talking to the person
def _styled():
    """Colors and an indent to match install-server.sh, on a terminal that takes them (never piped, never with
    NO_COLOR or SWITCHBOARD_PLAIN)."""
    return (sys.stdout.isatty() and not os.environ.get('NO_COLOR') and not os.environ.get('SWITCHBOARD_PLAIN')
            and os.environ.get('TERM', 'dumb') not in ('dumb', 'unknown', '') and not IS_WIN)


ACC, B, D, R = '\033[38;5;80m', '\033[1m', '\033[2m', '\033[0m'
STEP_RE = re.compile(r'^(\n?)(Step \d of \d)(: .*)$')
OPTION_RE = re.compile(r'^(\s+)(\d+)\. (.*)$')


def _paint(text):
    """One printed block, styled: indented two spaces, step titles bold, option numbers in the accent color."""
    out = []
    for line in str(text).split('\n'):
        m = STEP_RE.match(line)
        if m:
            line = f'{B}{ACC}{m.group(2)}{R}{B}{m.group(3)}{R}'
        elif (m := OPTION_RE.match(line)):
            line = f'{m.group(1)}{ACC}{m.group(2)}.{R} {m.group(3)}'
        out.append(f'  {line}' if line else line)
    return '\n'.join(out)


class Stopped(Exception):
    """The input ended before a required answer."""


class Ask:
    def __init__(self, yes=False, inp=input, out=print):
        self.yes, self.inp, self.out = yes, inp, out
        self.styled = inp is input and out is print and _styled()
        if self.styled:
            self.out = lambda text='': print(_paint(text))

    def line(self, prompt, default='', must=False):
        """What was typed, or the default. must: the end of the input stops the step (Stopped) instead."""
        if self.yes:
            return default
        try:
            if self.styled:
                v = self.inp(f'  {prompt}' + (f' {D}[{default}]{R}' if default else '') + ': ').strip()
            else:
                v = self.inp(f'{prompt}' + (f' [{default}]' if default else '') + ': ').strip()
        except EOFError:
            if must:
                raise Stopped()
            return default
        return v or default

    def choose(self, prompt, options, default=1, must=False):
        """options: [label]; returns the index picked (0-based)."""
        for i, o in enumerate(options, 1):
            self.out(f'  {i}. {o}')
        while True:
            v = self.line(prompt, str(default), must=must)
            if v.isdigit() and 1 <= int(v) <= len(options):
                return int(v) - 1
            self.out(f'  Type a number from 1 to {len(options)}.')

    def yes_no(self, prompt, default=True):
        v = self.line(prompt + (' (Y/n)' if default else ' (y/N)'), 'y' if default else 'n').lower()
        return v.startswith('y')


# ---------------------------------------------------------------- steps
def step_connection(ask, helper=None):
    if ask.yes:
        return
    if helper is None:
        sys.path.insert(0, _server_folder('nodes.py'))
        try:
            import nodes as helper
        finally:
            sys.path.pop(0)
    try:
        status = helper.connection()
    except OSError as e:
        ask.out(f"Couldn't check the helper. {e} Choose later in Settings > Connections.")
        return
    ask.out('How should your devices connect? You can change this in Settings > Connections.')
    ask.out('This applies to device keys. Your server addresses stay the same.')
    ask.out('What is Tailscale? https://tailscale.com/docs/concepts/what-is-tailscale')
    ask.out('Set up Tailscale: https://tailscale.com/docs/how-to/quickstart')
    choices = [
        ('later', 'Choose later. Keep the current connection.'),
        ('tailscale', 'My own Tailscale. For the most privacy, set it up on both devices. Only Tailscale may use its relay.'),
        ('custom', 'My own relay. Its operator sees connection details and traffic volume but cannot read chats or files.'),
        ('same_network', 'Same network. Use a pairing link and the home address. No relay.'),
    ]
    if status['available']:
        choices.append(('switchboard', 'Switchboard relay. Easy setup. We see device IDs, addresses, who connects, when and how much. '
                                        'We cannot read chats or files. Relay files slow after 250 MB and stop at 1 GB per home each month. Chats stay unlimited.'))
    else:
        ask.out("Switchboard relay isn't available yet. Use Tailscale or connect on the same network.")
    while True:
        method, label = choices[ask.choose('Connection', [label for _, label in choices])]
        if method == 'later':
            return
        url = ask.line('Relay HTTPS address') if method == 'custom' else None
        if ask.choose('Changing the relay can disconnect devices.', ['Back', 'Use ' + label.split('.')[0]]):
            try:
                helper.set_connection(method, url)
                ask.out('Connection saved. Update your other devices or pair them again.')
                return
            except (OSError, ValueError) as e:
                ask.out(f"Couldn't confirm the connection. {e} Check Settings > Connections.")


def step_address(api, ask, given=None):
    ask.out('\nStep 1 of 4: the server\'s address')
    ask.out('Choose the home address for devices that connect by address.')
    found = candidates()
    try:  # the address picked last time comes first
        before = json.loads((CFG / 'setup.json').read_text(encoding='utf-8')).get('address')
    except (OSError, ValueError, AttributeError):
        before = None
    if before:
        found = [(before, 'what you picked before')] + [(a, n) for a, n in found if a != before]
    if given:
        address = given
    elif not found:
        address = ask.line('Type this computer\'s address (an IP or a name)')
    else:
        i = ask.choose('Which one should they use?',
                       [f'{a}  ({note})' for a, note in found] + ['Another address'])
        address = found[i][0] if i < len(found) else ask.line('Address')
    while not valid_address(address):
        if ask.yes:
            raise SystemExit(f'setup: "{address}" is not an address')
        try:
            address = ask.line('That is not an address. Type an IP or a name, like 10.0.0.5 or studio.local', must=True)
        except Stopped:
            raise SystemExit('setup: no address chosen.')
    if save_address(address, [a for a, _ in found], ask):
        ask.out('Saved. Restarting the server so it answers there...')
        restart_server()
        api.wait_up(45)
    if keys_only():
        ask.out('Keys only is still on. Other devices need a pairing link.')
    else:
        ask.out(f'Home address for the Switchboard app: {_host(address)}:{PORT}')
    (CFG / 'setup.json').write_text(json.dumps({'address': address}, indent=1))
    return address


def hub_up():
    try:
        urllib.request.urlopen(f'http://127.0.0.1:{HUB_PORT}/healthz', timeout=3).close()
        return True
    except OSError:
        return False


def link_lines(address, code):
    """What to paste on the new machine. The install script comes from the server's downloads, so nothing here
    depends on the internet."""
    address = _host(address)
    dl = f'http://{address}:{DOWNLOADS_PORT}'
    shell_host = f'"{address}"' if ':' in address else address
    script = f'"{dl}/install-agent.sh"' if ':' in address else f'{dl}/install-agent.sh'
    at = (PORT, DOWNLOADS_PORT, HUB_PORT)
    more, more_win = ports.unix_args(at), ports.windows_args(at)
    unix = f'curl -fsSL {script} | bash -s -- --server {shell_host} --code {code}{more}'
    unix_nocurl = (f'python3 -c "import urllib.request,sys; sys.stdout.write(urllib.request.urlopen(\'{dl}/install-agent.sh\')'
                   f'.read().decode())" | bash -s -- --server {shell_host} --code {code}{more}')
    win = f'& ([scriptblock]::Create((iwr -UseBasicParsing {dl}/install-agent.ps1).Content)) -Server {shell_host} -Code {code}{more_win}'
    return {'mac': unix, 'linux': unix, 'linux (no curl)': unix_nocurl, 'windows': win}


def wait_new(api, before, ask, minutes=10):
    """Wait for machines that weren't there before (two linked at once both count); their names."""
    ask.out('Waiting for it to link (this window keeps waiting while you paste the line; Ctrl+C stops)...')
    end = time.time() + minutes * 60
    try:
        while time.time() < end:
            new = [m for m in api.machines() if m['name'] not in before]
            for m in new:
                ask.out(f'Linked: {m["label"]} ({m["os"] or "its system is not known yet"}).')
            if new:
                return [m['name'] for m in new]
            time.sleep(2)
    except KeyboardInterrupt:
        ask.out('')
    ask.out('It hasn\'t linked yet. When it has, it shows up in Settings, Computers.')
    return []


def link_code(api, address, ask):
    """Add a machine with a code (the hub links it; no ssh)."""
    r = api.call('POST', '/api/pair', {})
    lines = link_lines(address, r['code'])
    ask.out(f'\nCode {r["code"]} works once, for 10 minutes. On the new computer, paste the line for its system:')
    for k, v in lines.items():
        ask.out(f'\n  {k}:\n    {v}')
    ask.out('')
    return r['code'], lines


def ssh_tool(argv):
    try:
        return subprocess.run(argv, capture_output=True, text=True, errors='replace')
    except FileNotFoundError as e:
        raise RuntimeError(f'{argv[0]} is missing on this computer. Install the OpenSSH client or add a computer with a code.') from e


def ssh_key():
    """The server's key for machines reached over ssh (made once)."""
    pub = KEY.with_name(KEY.name + '.pub')
    if not pub.exists():
        KEY.parent.mkdir(mode=0o700, exist_ok=True)
        r = ssh_tool(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-C', f'switchboard@{socket.gethostname()}', '-f', str(KEY)])
        if r.returncode != 0:
            raise RuntimeError(f'could not make an ssh key: {r.stderr.strip()}')
    return pub.read_text(encoding='utf-8').strip()


def ssh_lines(address, pub):
    address = _host(address)
    dl = f'http://{address}:{DOWNLOADS_PORT}'
    shell_host = f'"{address}"' if ':' in address else address
    script = f'"{dl}/install-agent.sh"' if ':' in address else f'{dl}/install-agent.sh'
    at = (PORT, DOWNLOADS_PORT, HUB_PORT)
    unix = f'curl -fsSL {script} | bash -s -- --server {shell_host} --ssh-key "{pub}"{ports.unix_args(at)}'
    return {'mac': unix, 'linux': unix,
            'windows': f'& ([scriptblock]::Create((iwr -UseBasicParsing {dl}/install-agent.ps1).Content)) -Server {shell_host} -SshKey "{pub}"{ports.windows_args(at)}'}


def known_host(host):
    """Trust the machine's ssh host key the first time (ssh in the background can't ask)."""
    h = host.split('@')[-1]
    if ssh_tool(['ssh-keygen', '-F', h]).returncode == 0:
        return
    if not shutil.which('ssh-keyscan'):
        raise RuntimeError('ssh-keyscan is missing on this computer. Install the OpenSSH client or add a computer with a code.')
    keys = _run(['ssh-keyscan', '-T', '5', h], timeout=15)
    if keys.strip():
        kh = Path.home() / '.ssh' / 'known_hosts'
        with kh.open('a') as f:
            f.write(keys if keys.endswith('\n') else keys + '\n')


def add_ssh(api, name, target, label=None, os_=''):
    known_host(target)
    api.call('POST', '/api/machines', {'op': 'add', 'name': name, 'label': label or name, 'target': target, 'os': os_})
    return name


def pick_folder(api, name, ask):
    """Browse the machine's folders one level at a time; returns the folder for new sessions (~/... form)."""
    # Folders come relative to the machine's current folder: the one set before, else its home folder.
    root = next((m.get('root') for m in api.machines() if m['name'] == name), None) or '~'
    if ask.yes:
        return _join(root, '')
    here = ''
    while True:
        try:
            kids = api.call('GET', f'/api/folders/{name}?parent={urllib.request.quote(here)}', timeout=30).get('folders')
            if not isinstance(kids, list) or any(not isinstance(k, dict) or not isinstance(k.get('name'), str)
                                                 or not isinstance(k.get('folder'), str) for k in kids):
                raise RuntimeError('the computer did not return a folder list')
        except RuntimeError as e:
            ask.out(f'Could not look at its folders ({e}).')
            return ask.line('Type its Claude folder', _join(root, here), must=True)
        ask.out(f'\n  {_join(root, here)}')
        start = 0
        while True:
            for i, k in enumerate(kids[start:start + 40], start + 1):
                ask.out(f'    {i}. {k["name"]}' + ('/' if k.get('kids') else ''))
            hint = '  Enter picks this folder, a number opens one, .. goes up'
            if start + 40 < len(kids):
                hint += ', n shows more'
            if start:
                hint += ', p shows the previous page'
            v = ask.line(hint, must=True)
            if v.lower() == 'n' and start + 40 < len(kids):
                start += 40
                continue
            if v.lower() == 'p' and start:
                start -= 40
                continue
            if v == '':
                return _join(root, here)
            if v == '..':
                here = here.rsplit('/', 1)[0] if '/' in here else ''
                break
            if v.isdecimal() and 1 <= int(v) <= len(kids):
                here = kids[int(v) - 1]['folder']
                break
            ask.out('  Type a number, .. or press Enter.')


def _join(root, rel):
    root = root or '~'
    base = root.rstrip('/\\')
    if rel:
        return f'{base}/{rel}'
    return root if not base or re.fullmatch(r'[A-Za-z]:', base) else base


def full_folder(f):
    """A folder as the machine reads it: ~/..., /..., or C:\\...; anything else is taken to be in the home folder
    (the agent would read it from wherever it happens to run)."""
    f = (f or '').strip()
    home = str(Path.home())
    if f == home or f.startswith(home + '/'):  # an unquoted ~ that this machine's shell already expanded
        f = '~' + f[len(home):]
    if not f or f == '~' or f.startswith(('~/', '~\\', '/', '\\')) or re.match(r'[A-Za-z]:[\\/]', f):
        return f or '~'
    while f.startswith('./'):
        f = f[2:]
    return '~' if f in ('', '.') else '~/' + f


def step_folder(api, name, ask, given=None):
    label = next((m['label'] for m in api.machines() if m['name'] == name), name)
    ask.out(f'\nThe Claude folder on {label}: where new sessions start and folders are picked from.')
    try:
        folder = full_folder(given or pick_folder(api, name, ask))
    except Stopped:
        ask.out('No folder chosen. The starting folder is unchanged.')
        return
    api.call('POST', '/api/machines', {'op': 'root', 'machine': name, 'root': folder})
    ask.out(f'{label}: new sessions start in {folder}.')


def controller():
    if not IS_WIN:
        return '~/.local/bin/switchboard'
    base = '$env:SWITCHBOARD_BASE' if os.environ.get('SWITCHBOARD_BASE') else r'$env:LOCALAPPDATA\Switchboard'
    return rf'powershell -NoProfile -ExecutionPolicy Bypass -File "{base}\switchboard.ps1"'


def pairing_command():
    return controller() + ' code'


def step_machines(api, address, ask):
    ask.out('\nStep 2 of 4: your computers')
    ask.out('A helper on each computer reports its chats. Link it with a code or use SSH (remote login).')
    if keys_only():
        ask.out('Keys only is on, so the lines below do not work from another computer. Get a code that does with: '
                + pairing_command())
    added = []
    while True:
        have = api.machines()
        if have:
            ask.out('Computers now: ' + ', '.join(f'{m["label"]} ({"online" if m.get("online") else "not answering yet"})' for m in have))
        opts = ['Add a computer with a code', 'Add a computer over ssh', 'Done']
        if not hub_up():
            opts[0] = 'Add a computer with a code (needs the hub, which is not running)'
        try:
            i = ask.choose('Pick one', opts, default=3 if have else 1, must=True)
        except Stopped:
            return added
        if i == 2:
            return added
        before = {m['name'] for m in have}
        try:
            if i == 0:
                link_code(api, address, ask)
                names = wait_new(api, before, ask)
            else:
                pub = ssh_key()
                ask.out('\nOn that computer, paste the line for its system. It installs the agent and lets this server in:')
                for k, v in ssh_lines(address, pub).items():
                    ask.out(f'\n  {k}:\n    {v}')
                target = ask.line('\nThen type how this server reaches it, as after ssh (user@host)')
                default = re.sub(r'[^a-z0-9]', '', target.split('@')[-1].split('.')[0].lower())[:32] or 'machine'
                name = ask.line('A short id for it (lowercase letters and digits)', default)
                label = ask.line('Its name in Switchboard', name.capitalize())
                add_ssh(api, name, target, label)
                ask.out(f'Added {label}.')
                names = [name]
        except (RuntimeError, OSError) as e:
            ask.out(f'That did not work: {e}')
            continue
        added += names


def _listed(options):
    return ', '.join(o['label'] for o in options)


def say_new(d, ask):
    """One mention of the settings that came with an update. They're off until someone turns them on."""
    new = [o for o in d['options'] if o['key'] in (d.get('new') or [])]
    if new:
        ask.out(f'New since you last looked: {_listed(new)}. ' + ('It\'s off.' if len(new) == 1 else 'They\'re off.'))
    return bool(new)


def say_chosen(d, ask):
    """The last word on the optional settings: what's on, and where to change it."""
    on = [o for o in d['options'] if o['on']]
    if not on:
        ask.out('All the optional settings are off.')
    else:
        ask.out('On now:')
        for o in on:
            ask.out(f'  {o["label"]}  ({o["where"]})')
    ask.out(f'To change these later, open Settings in the app or run: {controller()} setup')


def one_option(o, i, total, picked, ask):
    """Asks about one setting: True, False, or None to go back a step."""
    ask.out(f'\n{i} of {total}: {o["label"]}')
    ask.out(f'  {o["does"]}')
    ask.out(f'  {o["sends"]}')
    ask.out(f'  {o["usage"] or "Uses none of your plan."}')
    while True:
        v = ask.line('Turn it on? y, n, or b to go back', 'y' if picked else 'n', must=True).lower()
        if v in ('y', 'yes', 'n', 'no'):
            return v[0] == 'y'
        if v in ('b', 'back'):
            return None
        ask.out('  Type y, n or b.')


def pick_options(options, ask):
    """Goes through the settings one at a time, and back with b. {key: bool}, or None when they went back out of it.
    Nothing is saved on the way."""
    picks, i = {o['key']: o['on'] for o in options}, 0
    while True:
        if i < len(options):
            v = one_option(options[i], i + 1, len(options), picks[options[i]['key']], ask)
            if v is None:
                if i == 0:
                    return None
                i -= 1
                continue
            picks[options[i]['key']] = v
            i += 1
            continue
        on = [o for o in options if picks[o['key']]]
        ask.out('\nYou picked: ' + _listed(on) if on else '\nYou left everything off.')
        v = ask.line('Enter saves, b goes back', must=True).lower()
        if v == '':
            return picks
        if v in ('b', 'back'):
            i -= 1


def step_options(api, ask):
    """The optional settings, in the server's words (server/options.py). Enter changes nothing, so on a new server they
    all stay off. Choices are saved together at the end, so stopping halfway changes nothing either."""
    ask.out('\nStep 4 of 4: optional settings')
    try:
        d = api.call('GET', '/api/setup/options')
    except RuntimeError as e:
        ask.out(f'Could not read them ({e}). They\'re in the app, under Settings.')
        return
    options, sending = d['options'], False
    if ask.yes:
        return say_chosen(d, ask)
    ask.out('Some of these send chat text to Claude or change your Claude setup.'
            + ('' if any(o['on'] for o in options) else ' They\'re off unless you turn them on.'))
    try:
        while True:
            ask.out('')
            for o in options:
                ask.out(f'  {"on " if o["on"] else "off"}  {o["label"]}')
            say_new(d, ask)
            some = any(o['on'] for o in options)
            v = ask.line('Enter keeps these, c goes through them, o turns them all off' if some else
                         'Enter leaves them all off, c goes through them', must=True).lower()
            if v == '':
                picks = {}
            elif v == 'c':
                picks = pick_options(options, ask)
                if picks is None:
                    continue
            elif v == 'o' and some:
                picks = {o['key']: False for o in options}
            else:
                ask.out('  Type c' + (', o' if some else '') + ' or press Enter.')
                continue
            break
        now, sending = {o['key']: o['on'] for o in options}, True
        body = {k: v for k, v in picks.items() if v != now[k]}
        if d.get('ask'):  # the app would ask an earlier install about these (#276): this is the answer
            body['answered'] = True
        d = api.call('POST', '/api/setup/options', body)
    except (Stopped, KeyboardInterrupt):
        if sending:
            ask.out(f'\nStopped while saving, so these may have changed. To see them, run: {controller()} setup --options')
            return
        ask.out('\nStopped, so none of these changed.')
    except RuntimeError as e:
        ask.out(f"Couldn't confirm the save ({e}). Check with: {controller()} setup --options")
        return
    ask.out('')
    say_chosen(d, ask)


def parse_set(specs):
    """--set KEY=on, or several with commas between them: {key: bool}. ValueError says what's wrong."""
    out = {}
    for spec in ','.join(specs).split(','):
        key, eq, v = spec.strip().partition('=')
        if not key and not eq:
            continue
        if not key or v.lower() not in ('on', 'off'):
            raise ValueError(f'--set takes setting=on or setting=off, got {spec.strip()}')
        out[key] = v.lower() == 'on'
    return out


def main(argv=None):
    try:
        return run_setup(argv)
    except (RuntimeError, OSError) as e:
        command = controller()
        print(f'setup: {e}. Check {command} status, then continue with {command} setup.', file=sys.stderr)
        return 1


def run_setup(argv=None):
    p = argparse.ArgumentParser(description='First-run setup for a Switchboard server.')
    p.add_argument('--address', help='the address devices use for this server')
    p.add_argument('--code', action='store_true', help='print a code and the lines that link a computer, then stop')
    p.add_argument('--ssh', action='append', default=[], metavar='ID=USER@HOST', help='add a computer reached over ssh')
    p.add_argument('--root', action='append', default=[], metavar='ID=FOLDER', help="set a computer's Claude folder")
    p.add_argument('--ssh-key', action='store_true', help="print this server's ssh public key (made the first time)")
    p.add_argument('--options', action='store_true', help='list the optional settings, and which are on')
    p.add_argument('--set', action='append', default=[], metavar='SETTING=on|off', help='turn an optional setting on or off')
    p.add_argument('--new-options', action='store_true', help=argparse.SUPPRESS)  # the installer, after an update
    p.add_argument('--yes', '-y', action='store_true', help='take the suggested answer everywhere')
    p.add_argument('--json', action='store_true', help='with --code: print JSON')
    p.add_argument('--server', default=LOCAL, help=argparse.SUPPRESS)
    a = p.parse_args(argv)
    try:
        chosen = parse_set(a.set)
        if a.address and (chosen or a.options) and not valid_address(a.address):  # before anything is saved
            raise ValueError(f'"{a.address}" is not an address')
    except ValueError as e:
        print(f'setup: {e}', file=sys.stderr)
        return 2
    ask = Ask(yes=a.yes or bool(a.ssh or a.root or a.code) or not sys.stdin.isatty())
    api = Api(a.server)
    try:
        api.wait_up(20)
    except RuntimeError as e:
        command = controller()
        print(f'setup: {e}. Start it with: {command} start', file=sys.stderr)
        return 1
    try:
        saved = json.loads((CFG / 'setup.json').read_text(encoding='utf-8')).get('address')
    except (OSError, ValueError, AttributeError):
        saved = None
    if a.ssh_key:
        print(ssh_key())
        return 0
    if a.options or a.new_options or chosen:
        try:
            d = api.call('POST', '/api/setup/options', chosen) if chosen else api.call('GET', '/api/setup/options')
            if a.new_options:
                if say_new(d, ask):
                    ask.out(f'You can turn it on in Settings in the app, or with: {controller()} setup' if len(d['new']) == 1 else
                            f'You can turn them on in Settings in the app, or with: {controller()} setup')
                    api.call('POST', '/api/setup/options', {})
            elif a.options:
                for o in d['options']:
                    ask.out(f'{o["key"]:<22} {"on " if o["on"] else "off"}  {o["label"]}')
            else:
                say_chosen(d, ask)
        except RuntimeError as e:
            print(f'setup: {e}', file=sys.stderr)
            return 1
        if not (a.ssh or a.root or a.code):
            if a.address:
                step_address(api, ask, a.address)
            return 0
    if a.code:
        address = a.address or saved or (candidates() or [(lan_ip() or '127.0.0.1', '')])[0][0]
        api.host = address
        if not a.json:
            link_code(api, address, ask)
            return 0
        r = api.call('POST', '/api/pair', {})
        out = {'code': r['code'], 'expires': r['expires'], 'hub': f'{_host(address)}:{HUB_PORT}', 'lines': link_lines(address, r['code'])}
        print(json.dumps(out, indent=1))
        return 0
    if a.ssh or a.root:
        for spec in a.ssh:
            name, _, target = spec.partition('=')
            if not NAME_RE.fullmatch(name) or not target:
                print(f'setup: --ssh takes id=user@host, got {spec}', file=sys.stderr)
                return 2
            add_ssh(api, name, target, name.capitalize())
            print(f'Added {name} ({target}).')
        if a.address:
            step_address(api, ask, a.address)
        for spec in a.root:
            name, _, folder = spec.partition('=')
            step_folder(api, name, ask, folder or None)
        return 0
    ask.out('Switchboard setup. Press Enter to take the suggested answer in [brackets].')
    step_connection(ask)
    address = step_address(api, ask, a.address)
    api.host = address
    if ask.yes:
        ask.out(f'\nStep 2 of 4: your computers (skipped; add them with: {controller()} setup)')
        added = []
    else:
        added = step_machines(api, address, ask)
    ask.out('\nStep 3 of 4: Claude folders')
    have = api.machines()
    todo = [m for m in have if m['name'] in added or not m.get('root')]
    if not have:
        ask.out(f'No computers yet. Add them any time with: {controller()} setup')
    elif not todo:
        ask.out('Every computer has its Claude folder already.')
    for m in todo:
        if not m.get('online'):
            ask.out(f'{m["label"]} is not answering yet; set its folder later in Settings, Computers.')
            continue
        try:
            step_folder(api, m['name'], ask)
        except RuntimeError as e:
            ask.out(f'{m["label"]}: {e}')
    step_options(api, ask)
    if keys_only():
        ask.out(f'\nAll set. For a pairing link to paste into the Switchboard app, run this on the home computer:\n{pairing_command()}')
    else:
        ask.out(f'\nAll set. In the Switchboard desktop app, choose Connect by address and enter {_host(address)}:{PORT}.')
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print(f'\nStopped. Run it again any time: {controller()} setup')
        sys.exit(130)
