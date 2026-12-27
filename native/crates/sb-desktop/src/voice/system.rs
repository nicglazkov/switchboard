//! Only installed, local speech engines. No temp files, shell interpolation,
//! command-line speech, diagnostic output or network fallback.
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Audio {
    child: Option<Child>,
    result: Option<Receiver<String>>,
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
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $info = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
            Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1
        if (!$info) { [Console]::WriteLine('ENo English speech recognition is installed. You can still type.'); exit }
        $ear = [System.Speech.Recognition.SpeechRecognitionEngine]::new($info)
        $ear.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
        $ear.SetInputToDefaultAudioDevice()
        $heard = $ear.Recognize([TimeSpan]::FromSeconds(10))
        $ear.Dispose()
        if ($heard -and $heard.Confidence -ge 0.65) { [Console]::WriteLine('R' + $heard.Text) }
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

impl Audio {
    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        let mut cmd = command(say.is_some())?;
        let fail = "Speech is unavailable. Check your microphone or type instead.";
        let child = self.child.insert(
            cmd.stderr(Stdio::null())
                .stdin(if say.is_some() { Stdio::piped() } else { Stdio::null() })
                .stdout(if say.is_some() { Stdio::null() } else { Stdio::piped() })
                .spawn()
                .map_err(|_| fail)?,
        );
        if let Some(text) = say {
            child.stdin.take().ok_or(fail)?.write_all(text.as_bytes()).map_err(|_| fail)?;
        } else {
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
                    let turn = if value.starts_with('{') {
                        let Ok(json) = serde_json::from_str::<serde_json::Value>(value) else { continue };
                        let Some(text) = json["t"].as_str().or(json["text"].as_str()) else { continue };
                        format!("R{text}")
                    } else {
                        format!("R{value}")
                    };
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
                Ok(line) => Some(line),
                Err(TryRecvError::Empty) => None,
                Err(_) => Some("EI couldn’t hear you. Check your microphone or type instead.".into()),
            };
        }
        let status = self.child.as_mut()?.try_wait().ok()??;
        Some(if status.success() { "D" } else { "EI couldn’t speak. You can still type." }.into())
    }

    pub fn stop(&mut self) {
        self.result = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
