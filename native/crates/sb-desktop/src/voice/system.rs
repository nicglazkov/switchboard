//! Only installed, local speech engines. No temp files, shell interpolation,
//! command-line speech, diagnostic output or network fallback.
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Audio {
    child: Option<OwnedChild>,
    result: Option<Receiver<String>>,
}

struct OwnedChild {
    process: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
fn spawn_owned(cmd: &mut Command) -> std::io::Result<OwnedChild> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // No inherited job handle. Closing our last handle terminates even a blocked recognizer.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::addr_of!(limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let mut process = cmd.spawn()?;
        if AssignProcessToJobObject(raw, process.as_raw_handle()) == 0 {
            let error = std::io::Error::last_os_error();
            let _ = process.kill();
            let _ = process.wait();
            return Err(error);
        }
        Ok(OwnedChild { process, _job: job })
    }
}

#[cfg(not(windows))]
fn spawn_owned(cmd: &mut Command) -> std::io::Result<OwnedChild> {
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        let parent = libc::getpid();
        // Only async-signal-safe operations between fork and exec.
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 || libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ECANCELED));
            }
            Ok(())
        });
    }
    cmd.spawn().map(|process| OwnedChild { process })
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn command(speak: bool) -> Result<Command, &'static str> {
    let windows = std::env::var_os("SystemRoot").ok_or("Windows speech is unavailable.")?;
    let shell = std::path::PathBuf::from(windows).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = sb_core::quiet::command(shell);
    let script = if speak {
        r#"
        [Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
        $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
        $voice.Speak([Console]::In.ReadToEnd())
        $voice.Dispose()
        "#
    } else {
        r#"
        if ([Console]::OpenStandardInput().ReadByte() -ne 1) { exit 1 }
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $info = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
            Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1
        if (!$info) { [Console]::WriteLine('ENo English speech recognition is installed. You can still type.'); exit }
        $ear = [System.Speech.Recognition.SpeechRecognitionEngine]::new($info)
        $ear.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
        try {
            $ear.SetInputToDefaultAudioDevice()
            $heard = $ear.Recognize([TimeSpan]::FromSeconds(10))
        } catch {
            [Console]::WriteLine('ECheck the default microphone and microphone access, then press Talk.')
            exit
        } finally {
            $ear.Dispose()
        }
        if ($heard -and $heard.Confidence -ge 0.65) { [Console]::WriteLine('R' + $heard.Text) } else { [Console]::WriteLine('F') }
        "#
    };
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Speech; {script}"));
    Ok(cmd)
}

#[cfg(not(windows))]
fn command(speak: bool) -> Result<Command, &'static str> {
    let names: &[&str] = if speak { &["espeak-ng", "espeak"] } else { &["pocketsphinx", "pocketsphinx_continuous"] };
    for name in names {
        for dir in ["/usr/bin", "/usr/local/bin"] {
            let path = std::path::Path::new(dir).join(name);
            if !path.is_file() {
                continue;
            }
            let mut cmd = sb_core::quiet::command(path);
            match *name {
                "pocketsphinx" => {
                    cmd.arg("live");
                }
                "pocketsphinx_continuous" => {
                    cmd.args(["-inmic", "yes", "-logfn", "/dev/null"]);
                }
                _ => {
                    cmd.arg("--stdin");
                }
            }
            return Ok(cmd);
        }
    }
    Err(if speak {
        "No local voice is available. You can still type."
    } else {
        "No supported speech recognition is installed. You can still type."
    })
}

#[cfg(not(windows))]
fn recognition(value: &str, legacy: bool) -> Option<String> {
    // Modern PocketSphinx prints JSON. The older binary prints plain text.
    // Never treat a status line or a broken JSON record as a spoken request.
    let text = if legacy {
        if value.contains([':', '{', '}', '[', ']']) || value == "(null)" {
            return None;
        }
        value.to_owned()
    } else {
        let json = serde_json::from_str::<serde_json::Value>(value).ok()?;
        json["t"].as_str().or(json["text"].as_str())?.to_owned()
    };
    let text = text.trim();
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| format!("R{text}"))
}

#[cfg(all(test, not(windows)))]
#[test]
fn speech_uses_only_recognized_text() {
    assert_eq!(recognition(r#"{"t":"yes"}"#, false).as_deref(), Some("Ryes"));
    assert_eq!(recognition("no", true).as_deref(), Some("Rno"));
    for line in ["yes", "READY...", "{", "{}", r#"{"text":" "}"#] {
        assert_eq!(recognition(line, false), None);
    }
    assert_eq!(recognition("INFO: recording", true), None);
}

#[cfg(all(test, windows))]
#[test]
fn speech_uses_the_local_default_input_and_handles_disconnect() {
    let cmd = command(false).unwrap();
    let script = cmd.get_args().last().unwrap().to_string_lossy();
    assert!(script.contains("SetInputToDefaultAudioDevice") && script.contains("ECheck the default microphone"));
    assert!(script.find("ReadByte()").unwrap() < script.find("SetInputToDefaultAudioDevice").unwrap());
    assert!(script.contains("finally") && script.contains("Dispose()"));
}

impl Audio {
    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        let mut cmd = command(say.is_some())?;
        #[cfg(not(windows))]
        let legacy = std::path::Path::new(cmd.get_program()).ends_with("pocketsphinx_continuous");
        let fail = if say.is_some() {
            "Playback failed. Check the speakers and try again."
        } else {
            "Check the default microphone and press Talk to try again."
        };
        self.stop();
        cmd.stderr(Stdio::null())
            .stdin(if cfg!(windows) || say.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(if say.is_some() { Stdio::null() } else { Stdio::piped() });
        let child = &mut self.child.insert(spawn_owned(&mut cmd).map_err(|_| fail)?).process;
        if let Some(text) = say {
            let mut pipe = child.stdin.take().ok_or(fail)?;
            let bytes = text.as_bytes().to_vec();
            let (tx, rx) = mpsc::channel();
            self.result = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(if pipe.write_all(&bytes).is_ok() { String::new() } else { format!("E{fail}") });
            });
        } else {
            // Only permit microphone access after job assignment. EOF before that means parent death.
            #[cfg(windows)]
            child.stdin.take().ok_or(fail)?.write_all(&[1]).map_err(|_| fail)?;
            let out = child.stdout.take().ok_or(fail)?;
            let (tx, rx) = mpsc::channel();
            self.result = Some(rx);
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let value = line.trim();
                    if value.is_empty() {
                        continue;
                    }
                    #[cfg(windows)]
                    let turn = value.to_owned();
                    #[cfg(not(windows))]
                    let Some(turn) = recognition(value, legacy) else { continue };
                    let _ = tx.send(turn);
                    break;
                }
            });
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<String> {
        if let Some(rx) = &self.result {
            return match rx.try_recv() {
                Ok(line) if line.is_empty() => {
                    self.result = None;
                    None
                }
                Ok(line) => Some(line),
                Err(TryRecvError::Empty) => None,
                Err(_) => Some("EI couldn’t hear you. Check your microphone or type instead.".into()),
            };
        }
        let status = self.child.as_mut()?.process.try_wait().ok()??;
        Some(if status.success() { "D" } else { "EI couldn’t speak. You can still type." }.into())
    }

    pub fn stop(&mut self) {
        self.result = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.process.kill();
            std::thread::spawn(move || {
                let _ = child.process.wait();
            });
        }
    }
}

impl Audio {
    pub fn mute(&mut self) {
        self.stop();
    }
    pub fn hush(&mut self) {
        self.stop();
    }
    pub fn seal(&mut self) {
        self.stop();
    }

    pub fn cue(&mut self, data: &'static [u8]) {
        std::thread::spawn(move || {
            #[cfg(windows)]
            let mut cmd = {
                let Some(root) = std::env::var_os("SystemRoot") else { return };
                let mut c = sb_core::quiet::command(
                    std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
                );
                c.args(["-NoProfile", "-NonInteractive", "-Command",
                    "$m = New-Object IO.MemoryStream; [Console]::OpenStandardInput().CopyTo($m); $m.Position=0; [Media.SoundPlayer]::new($m).PlaySync()"]);
                c
            };
            #[cfg(not(windows))]
            let mut cmd = sb_core::quiet::command("/usr/bin/aplay");
            if let Ok(mut child) = spawn_owned(cmd.stdin(Stdio::piped()).stderr(Stdio::null()).stdout(Stdio::null())) {
                if let Some(mut input) = child.process.stdin.take() {
                    let _ = input.write_all(data);
                }
                let _ = child.process.wait();
            }
        });
    }
}
