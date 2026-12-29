"""The Windows installers in a user folder with a space, an apostrophe, an & or an accent in its name. The parts that pass
such a path on are taken out of the scripts and run by PowerShell on Linux or a Mac, and a real program notes what it
receives. $PSNativeCommandArgumentPassing = 'Legacy' passes arguments as Windows PowerShell 5.1 does, which drops the
quotes inside them. Skipped where there is no pwsh (or SB_TEST_PWSH, the path of one)."""
import json, os, re, shutil, subprocess, sys, tempfile, unittest
import xml.etree.ElementTree as ET
from pathlib import Path

INSTALL = Path(__file__).resolve().parents[1] / 'scripts' / 'install'
PWSH = os.environ.get('SB_TEST_PWSH') or shutil.which('pwsh')
NOTES = '''#!%s
import json, os, sys
from pathlib import Path
a = sys.argv[1:]
text = Path(a[a.index('/XML') + 1]).read_bytes().decode('utf-16') if '/XML' in a else ''
with open(os.environ['NOTED'], 'a') as f:
    f.write(json.dumps([a, text]) + '\\n')
''' % sys.executable
NS = '{http://schemas.microsoft.com/windows/2004/02/mit/task}'


@unittest.skipUnless(PWSH and os.name != 'nt', 'needs pwsh, on Linux or a Mac')
class Paths(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='sb-paths-')).resolve()
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        (self.tmp / 'bin').mkdir()
        self.noted = self.tmp / 'noted'

    def run_ps(self, text, **env):
        env = dict(HOME=str(self.tmp), PATH=f"{self.tmp / 'bin'}:/usr/bin:/bin", LANG='C.UTF-8', NOTED=str(self.noted),
                   DOTNET_SYSTEM_GLOBALIZATION_INVARIANT='1', POWERSHELL_TELEMETRY_OPTOUT='1', **env)
        script = self.tmp / 'run.ps1'
        script.write_text("$ErrorActionPreference = 'Stop'\n$PSNativeCommandArgumentPassing = 'Legacy'\n" + text, encoding='utf-8-sig')
        r = subprocess.run([PWSH, '-NoProfile', '-File', str(script)], env=env, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout.strip()

    def tool(self, name, text):
        (self.tmp / 'bin' / name).write_text(text)
        (self.tmp / 'bin' / name).chmod(0o755)

    def test_a_logon_task_runs_the_script_in_that_folder(self):
        self.tool('schtasks', NOTES)
        text = (INSTALL / 'install-server.ps1').read_text(encoding='utf-8')
        part = text[text.index('function LogonTask('):text.index('\n$HadOld = Test-Path $App')]
        for user in ('Jane', 'Jane Doe', "O'Brien", 'José 名前 & co'):
            with self.subTest(user=user):
                self.noted.unlink(missing_ok=True)
                base = self.tmp / user
                base.mkdir()
                self.run_ps('$Base = $env:BASE\n' + part + "\nLogonTask 'SwitchboardServer'",
                            BASE=str(base), USERDOMAIN='PC & co', USERNAME=user)
                (args, xml), = [json.loads(line) for line in self.noted.read_text().splitlines()]
                self.assertEqual(args[:5], ['/Create', '/F', '/TN', 'SwitchboardServer', '/XML'])
                self.assertEqual(len(args), 6)
                task = ET.fromstring(xml.split('?>', 1)[1])
                self.assertEqual(task.findtext(f'.//{NS}Command'), 'wscript.exe')
                self.assertEqual(task.findtext(f'.//{NS}Arguments'), f'"{base / "SwitchboardServer.vbs"}"')
                # this person's sign-in only: anybody's needs an administrator
                self.assertEqual([u.text for u in task.iter(f'{NS}UserId')], [f'PC & co\\{user}'] * 2)
                self.assertFalse(Path(args[5]).exists(), 'the file is only for schtasks')

    def test_checksums_from_a_text_or_binary_web_response(self):
        text = (INSTALL / 'install-agent.ps1').read_text(encoding='ascii')
        part = text[text.index('function PinOf('):text.index('\n$Py = $null')]
        out = self.run_ps(part + """
$list = "abc  sb.py`r`ndef *switchboard-node.exe`r`n"
PinOf $list 'sb.py'
PinOf ([Text.Encoding]::UTF8.GetBytes($list)) 'switchboard-node.exe'
PinOf $list 'missing'
""")
        self.assertEqual(out.splitlines(), ['abc', 'def'])

    def test_only_a_home_without_a_hub_needs_the_openssh_client(self):
        text = (INSTALL / 'install-server.ps1').read_text(encoding='ascii')
        part = text[text.index('if (Get-Command ssh '):text.index('# ---------------------------------------------------------------- the ports')]
        out = self.run_ps("""
function Get-Command { return $null }
function Say($m) { 'ok' }
function Die($m) { 'missing' }
function Test-Path { return $true }
$HubSrc = 'kit'
""" + part + '$HubSrc = $null\n' + part + '$NoHub = $true\n' + part)
        self.assertEqual(out.splitlines(), ['ok', 'ok', 'missing'])

    def test_helper_setup_only_promises_a_board_row_after_linking(self):
        text = (INSTALL / 'install-agent.ps1').read_text(encoding='ascii')
        self.assertNotIn('irm https://claude.ai/install.ps1', text)
        self.assertIn('run this again with -Update', text)
        self.assertIn("Downloading Switchboard's Python", text)
        part = text[text.index("    if ($Code -or $Pair) { Say 'Done."):text.rindex('} finally {')]
        script = 'function Say($m) { $m }\n'
        self.assertIn('Add a computer', self.run_ps(script + part))
        self.assertIn('shows up', self.run_ps(script + "$Code = 'test'\n" + part))
        self.assertNotIn('shows up', self.run_ps(script + "$SshKey = 'test'\n" + part))

    def test_the_helpers_installer_finds_this_pcs_python(self):
        text = (INSTALL / 'install-agent.ps1').read_text(encoding='utf-8')
        part = text[text.index('function Quietly('):text.index('\nfunction Die(')] + '\n' + text[text.index("foreach ($c in @('python', 'py'))"):text.index('\nif (-not $Py) {')]
        folder = self.tmp / "Jane O'Brien"
        folder.mkdir()
        (folder / 'python').symlink_to(sys.executable)
        out = self.run_ps('$Py = $null; $env:PATH = $env:FOLDER\n' + part + '\n"found $Py"', FOLDER=str(folder))
        self.assertRegex(out, r'found /.*python')

    def test_the_line_for_ssh_keeps_each_path_in_one_piece(self):
        for user, want in (('Jane', 'command="C:/Home/Jane/py.exe C:/Home/Jane/sb.py rpc",no-port'),
                           ('名前', 'command="C:/Home/名前/py.exe C:/Home/名前/sb.py rpc",no-port'),
                           ('Jane Doe', r'command="\"C:/Home/Jane Doe/py.exe\" \"C:/Home/Jane Doe/sb.py\" rpc",no-port'),
                           ('Jane&co', r'command="\"C:/Home/Jane&co/py.exe\" \"C:/Home/Jane&co/sb.py\" rpc",no-port'),
                           ("O'Brien", 'command="\\"C:/Home/O\'Brien/py.exe\\" \\"C:/Home/O\'Brien/sb.py\\" rpc",no-port')):
            with self.subTest(user=user):
                out = self.ssh_line('', f'C:\\Home\\{user}\\py.exe', f'C:\\Home\\{user}\\sb.py')
                self.assertTrue(out.startswith(want), out)

    SHELLS = ('', 'C:/Windows/System32/cmd.exe', 'C:/x/powershell.exe', 'C:/x/7/pwsh.exe', 'C:/Program Files/Git/bin/bash.exe', 'install-agent.sh')

    def ssh_line(self, opens, py, sb):
        """The line that an installer would add to authorized_keys, or what it says when it refuses."""
        env = dict(PY=str(py), SB=str(sb), SSHKEY='ssh-ed25519 AAAA')
        if opens == 'install-agent.sh':
            sh = (INSTALL / 'install-agent.sh').read_text(encoding='utf-8')
            sh = ('die() { printf "refused %s" "$1"; exit 0; }\n' + sh[sh.index('  # The same names are refused'):sh.index("  keybody=$(")] +
                  sh[sh.index("  # (a path with more than plain"):sh.index('  { grep -vF "$keybody"')] + '\nprintf "%s" "$line"')
            return subprocess.run([os.environ.get('SB_BASH', 'bash'), '-c', sh], env=dict(os.environ, **env), capture_output=True, text=True, check=True).stdout
        text = (INSTALL / 'install-agent.ps1').read_text(encoding='utf-8')
        part = text[text.index("$body = ($SshKey -split ' ')[1]"):text.index("# Windows' OpenSSH reads an administrator's")]
        return self.run_ps('function SshShell { $env:OPENS }\nfunction Die($m) { "refused $m"; exit 0 }\n'
                           '$Py = $env:PY; $SbPath = $env:SB; $SshKey = $env:SSHKEY\n' + part + '\n$line', OPENS=opens, **env)

    def command(self, line):
        """As sshd reads it: up to the next quote with no backslash before it."""
        return re.match(r'command="((?:[^"\\]|\\.)*)",no-port-forwarding', line).group(1).replace('\\"', '"')

    def test_the_line_for_ssh_runs_only_the_helper(self):
        """The line is run by what OpenSSH opens, with a real folder of each name."""
        for n, name in enumerate(('plain', 'a b', 'R&D', "O'Brien", 'José 名前', 'a; touch made', "a & b's (x86)", '’; touch made; ’', '"q"')):
            folder = self.tmp / f'f{n}' / name
            folder.mkdir(parents=True)
            for py in (folder / 'py.exe', self.tmp / 'py.exe'):  # (one of the paths alone may need the quotes)
                py.write_text(f'#!{sys.executable}\nimport json, sys\nprint(json.dumps(sys.argv))\n')
                py.chmod(0o755)
                want = [str(py), str(folder / 'sb.py'), 'rpc']
                for opens in self.SHELLS[2:]:
                    with self.subTest(name=name, py=py.parent.name, opens=opens):
                        line = self.ssh_line(opens, *want[:2])
                        bash = not opens.endswith(('powershell.exe', 'pwsh.exe'))
                        if ('"' in name and opens != 'install-agent.sh') or ('’' in name and bash):
                            self.assertTrue(line.startswith('refused'), line)
                            continue
                        command = self.command(line)
                        r = subprocess.run(['bash', '-c', command] if bash else [PWSH, '-NoProfile', '-c', command], cwd=self.tmp, capture_output=True, text=True,
                                           env=dict(os.environ, HOME=str(self.tmp), DOTNET_SYSTEM_GLOBALIZATION_INVARIANT='1'))
                        self.assertTrue(r.stdout.startswith('['), (command, r.stdout, r.stderr))
                        self.assertEqual(json.loads(r.stdout), want, command)
                        self.assertFalse((self.tmp / 'made').exists(), command)
                        self.assertEqual("'" in command, name != 'plain', command)
                        if name != 'plain':
                            self.assertTrue(command.startswith("'" if bash else "& '"), command)

    def test_a_name_that_could_run_in_another_shell_is_refused(self):
        for opens in self.SHELLS:
            signs = '$`%“”„' + ('‘’‚‛' if opens.endswith(('bash.exe', '.sh')) else '')
            for sign in signs:
                for py, sb in ((f'/x/a{sign}b/py', '/x/sb.py'), ('/x/py', f'/x/a{sign}b/sb.py')):
                    with self.subTest(opens=opens, sign=sign, py=py):
                        out = self.ssh_line(opens, py, sb)
                        self.assertTrue(out.startswith('refused'), out)
                        self.assertIn(f'because of the {sign} in ', out)
                        self.assertRegex(out, r'Linking with a code works: run this with --?[Cc]ode ')

    def test_the_key_file_is_not_touched_before_that(self):
        for name, first, check in (('install-agent.ps1', 'New-Item -ItemType Directory -Force (Split-Path $file)', "-SshKey can't be used here"),
                                   ('install-agent.sh', 'mkdir -p "$HOME/.ssh"', "--ssh-key can't be used here")):
            text = (INSTALL / name).read_text(encoding='utf-8')
            self.assertLess(text.index(check), text.index(first), name)

    def test_the_line_for_ssh_with_cmd(self):
        """Without cmd here, only the text: inside double quotes cmd takes all of these as they are."""
        for opens in self.SHELLS[:2]:
            for name in ('a b', 'R&D', "O'Brien", 'a; b', "a & b's (x86)"):
                with self.subTest(opens=opens, name=name):
                    out = self.ssh_line(opens, f'C:\\Home\\{name}\\py.exe', 'C:\\Home\\sb.py')
                    self.assertTrue(out.startswith(f'command="\\"C:/Home/{name}/py.exe\\" \\"C:/Home/sb.py\\" rpc",no-port'), out)
            self.assertTrue(self.ssh_line(opens, 'C:\\Home\\py.exe', 'C:\\Home\\sb.py').startswith('command="C:/Home/py.exe C:/Home/sb.py rpc",'))

    def test_a_task_an_administrator_made_says_what_to_do(self):
        self.tool('schtasks', '#!/bin/sh\nexit 1\n')
        text = (INSTALL / 'install-server.ps1').read_text(encoding='utf-8')
        part = text[text.index('function LogonTask('):text.index('\n$HadOld = Test-Path $App')]
        out = self.run_ps('$Base = $env:HOME\n' + part + "\ntry { LogonTask 'SwitchboardServer' } catch { $_.Exception.Message }", USERDOMAIN='PC', USERNAME='x')
        self.assertIn('could not create the logon task SwitchboardServer. If it was made as administrator before, run this once in '
                      'PowerShell opened with "Run as administrator"', out)


if __name__ == '__main__':
    unittest.main()
