//! Only installed, local speech engines. No temp files, shell interpolation,
//! command-line speech, diagnostic output or network fallback.
use super::route;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const OUTPUT_CHANGED: &str = "The audio output changed. Check your headphones and press Resume.";
type Speaker = Arc<Mutex<Option<OwnedChild>>>;

struct Playback {
    speaker: Speaker,
    pipe: std::process::ChildStdin,
    #[cfg(windows)]
    ready: std::process::ChildStdout,
    bytes: Vec<u8>,
    result: mpsc::Sender<String>,
}

struct Monitor {
    requests: mpsc::Sender<Playback>,
    changed: Arc<AtomicBool>,
}

impl Monitor {
    fn begin() -> Self {
        let (send, rx) = mpsc::channel::<Playback>();
        let changed = Arc::new(AtomicBool::new(false));
        let alarm = changed.clone();
        std::thread::spawn(move || {
            let mut pin = route::Pin::default();
            pin.changed(route::current());
            let mut active: Option<Speaker> = None;
            let mut checked = Instant::now();
            loop {
                let next = if let Some(speaker) = &active {
                    match rx.recv_timeout(Duration::from_millis(250).saturating_sub(checked.elapsed())) {
                        Ok(next) => next,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            checked = Instant::now();
                            let stopped = speaker.lock().unwrap().is_none();
                            if stopped {
                                active = None;
                            } else if pin.changed(route::current()) {
                                alarm.store(true, Ordering::Release);
                                if let Some(child) = speaker.lock().unwrap().as_mut() {
                                    let _ = child.process.kill();
                                }
                                return;
                            }
                            continue;
                        }
                    }
                } else {
                    let Ok(next) = rx.recv() else { return };
                    next
                };
                let Playback {
                    speaker,
                    mut pipe,
                    bytes,
                    result,
                    #[cfg(windows)]
                    ready,
                } = next;
                // Wait for synthesis setup before checking the route and releasing text.
                #[cfg(windows)]
                if !matches!(BufReader::new(ready).lines().next(), Some(Ok(line)) if line == "ready") {
                    let _ = result.send("EI couldn’t speak. You can still type.".into());
                    continue;
                }
                if speaker.lock().unwrap().is_none() {
                    continue;
                }
                checked = Instant::now();
                if pin.changed(route::current()) {
                    alarm.store(true, Ordering::Release);
                    return;
                }
                if speaker.lock().unwrap().is_none() {
                    continue;
                }
                active = Some(speaker);
                std::thread::spawn(move || {
                    let ok = pipe.write_all(&bytes).is_ok();
                    let _ = result.send(if ok {
                        String::new()
                    } else {
                        "EPlayback failed. Check the speakers and try again.".into()
                    });
                });
            }
        });
        Self { requests: send, changed }
    }
}

#[derive(Default)]
pub(super) struct Audio {
    child: Option<OwnedChild>,
    speaker: Option<Speaker>,
    monitor: Option<Monitor>,
    #[cfg(not(windows))]
    recorder: Option<OwnedChild>,
    result: Option<Receiver<String>>,
}

pub(super) struct OwnedChild {
    pub(super) process: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
pub(super) fn spawn_owned(cmd: &mut Command) -> std::io::Result<OwnedChild> {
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
pub(super) fn spawn_owned(cmd: &mut Command) -> std::io::Result<OwnedChild> {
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
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
        [Console]::WriteLine('ready')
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
        function Write-Words($item) {
            $heard = $item.SourceEventArgs.Result
            if ($heard -and $heard.Confidence -ge 0.65) { [Console]::WriteLine('R' + ($heard.Text -replace '[\r\n]+',' ')) }
        }
        function Write-Fault($problem) {
            $code = if ($problem) { $problem.GetBaseException().HResult } else { 4 }
            if ($code -eq -2147024891) {
                [Console]::WriteLine('EAllow microphone access in Windows settings, then press Resume.')
            } else {
                [Console]::WriteLine("T$code")
            }
        }
        $ear = [System.Speech.Recognition.SpeechRecognitionEngine]::new($info)
        $ear.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
        try {
            $ear.SetInputToDefaultAudioDevice()
            $null = Register-ObjectEvent $ear SpeechRecognized -SourceIdentifier words
            $null = Register-ObjectEvent $ear RecognizeCompleted -SourceIdentifier ended
            $ear.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
            $last = 0
            $format = $ear.AudioFormat
            [Console]::WriteLine("I$($format.SamplesPerSecond) $($format.ChannelCount) 0")
            while ($true) {
                $events = @(Get-Event)
                $finished = $events | Where-Object { $_.SourceIdentifier -eq 'ended' } | Select-Object -First 1
                if ($finished) { [Console]::WriteLine('P') }
                foreach ($item in $events) {
                    Remove-Event -EventIdentifier $item.EventIdentifier
                    if ($item.SourceIdentifier -eq 'words') { Write-Words $item }
                }
                if ($finished) { Write-Fault $finished.SourceEventArgs.Error; break }
                $ticks = $ear.AudioPosition.Ticks
                if ($ticks -gt $last) {
                    $last = $ticks
                    [Console]::WriteLine('A')
                }
                if ($ear.AudioState -eq 'Speech') { [Console]::WriteLine('V') }
                Start-Sleep -Milliseconds 100
            }
        } catch {
            $problem = $_.Exception
            [Console]::WriteLine('P')
            foreach ($item in (Get-Event -SourceIdentifier words -ErrorAction SilentlyContinue)) {
                Write-Words $item
            }
            Write-Fault $problem
        } finally {
            $ear.Dispose()
        }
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
fn windows_waits_for_the_route_check_before_reading_the_reply() {
    let cmd = command(true).unwrap();
    let script = cmd.get_args().last().unwrap().to_string_lossy();
    let ready = script.find("WriteLine('ready')").unwrap();
    assert!(script.find("SpeechSynthesizer").unwrap() < ready);
    assert!(ready < script.find("ReadToEnd()").unwrap());
}

#[cfg(all(test, windows))]
#[test]
fn speech_uses_the_local_default_input_and_handles_disconnect() {
    let cmd = command(false).unwrap();
    let script = cmd.get_args().last().unwrap().to_string_lossy();
    assert!(script.contains("SetInputToDefaultAudioDevice") && script.contains("AudioPosition.Ticks"));
    assert!(script.find("ReadByte()").unwrap() < script.find("SetInputToDefaultAudioDevice").unwrap());
    assert!(script.contains("RecognizeMode]::Multiple"));
    assert!(script.contains("Remove-Event") && script.contains("RecognizeCompleted"));
    assert!(script.contains("Start-Sleep -Milliseconds 100"));
    assert!(script.contains("GetBaseException().HResult") && script.contains("EAllow microphone access"));
    for fault in ["Write-Fault $finished", "Write-Fault $problem"] {
        let before = script.split_once(fault).unwrap().0;
        let batch = before.rsplit_once("WriteLine('P')").unwrap().1;
        assert!(batch.contains("Write-Words $item"));
    }
    assert!(script.contains("finally") && script.contains("Dispose()"));
}

// A recognizer may wait for a complete phrase. Keep the previous words
// open while the person is already speaking the next one.
#[cfg(not(windows))]
fn active(bytes: &[u8], floor: &mut f64) -> bool {
    let energy = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let sample = f64::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.;
            sample * sample
        })
        .sum::<f64>();
    let level = (energy / (bytes.len() / 2).max(1) as f64).sqrt();
    *floor += (level - *floor) * if level < *floor { 0.6 } else { 0.045 };
    level > (1.5 * *floor).max(0.003)
}

#[cfg(all(test, not(windows)))]
#[test]
fn silent_buffers_do_not_extend_the_turn() {
    let mut floor = 0.001;
    assert!(!active(&[0; 3200], &mut floor));
    assert!(active(&[0, 32, 0, 224], &mut floor));
    assert!(!active(&[0; 3200], &mut floor));
}

#[cfg(not(windows))]
fn forward_pcm(mut pcm: impl std::io::Read, mut pipe: impl Write, status: mpsc::SyncSender<String>) {
    let mut bytes = [0; 3200];
    let mut floor = 0.001;
    while pcm.read_exact(&mut bytes).is_ok() && pipe.write_all(&bytes).is_ok() {
        if status.send("A".into()).is_err() {
            return;
        }
        if active(&bytes, &mut floor) && status.send("V".into()).is_err() {
            return;
        }
    }
    // Block dispatch before closing stdin. PocketSphinx may deliver its
    // final words only when it sees EOF.
    let _ = status.send("P".into());
    drop(pipe);
}

#[cfg(not(windows))]
fn read_transcript(out: impl BufRead, legacy: bool, tx: mpsc::SyncSender<String>) {
    for line in out.lines().map_while(Result::ok) {
        if let Some(turn) = recognition(line.trim(), legacy)
            && tx.send(turn).is_err()
        {
            return;
        }
    }
    // Only the transcript reader can say there are no more words. A
    // stalled reader after recorder EOF is covered by the seal deadline.
    if !legacy {
        let _ = tx.send("T5".into());
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn recorder_eof_keeps_final_words_before_recovery() {
    let (tx, rx) = mpsc::sync_channel(8);
    let mut sent = Vec::new();
    forward_pcm(&[0; 3200][..], &mut sent, tx.clone());
    assert_eq!(sent.len(), 3200);
    read_transcript(&br#"{"t":"last words"}"#[..], false, tx);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["A", "P", "Rlast words", "T5"]);
}

impl Audio {
    pub fn begin(&mut self) {
        self.stop();
        self.monitor = Some(Monitor::begin());
    }

    pub fn end_monitor(&mut self) {
        self.monitor = None;
    }

    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        self.stop();
        let started = self.open(say);
        if started.is_err() {
            self.stop();
        }
        started
    }

    fn open(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        let mut cmd = command(say.is_some())?;
        #[cfg(not(windows))]
        let legacy = std::path::Path::new(cmd.get_program()).ends_with("pocketsphinx_continuous");
        let fail = if say.is_some() {
            "Playback failed. Check the speakers and try again."
        } else {
            "Check the default microphone and press Resume to try again."
        };
        #[cfg(not(windows))]
        let capture = say.is_none() && !legacy;
        #[cfg(windows)]
        let capture = false;
        cmd.stderr(Stdio::null())
            .stdin(if cfg!(windows) || capture || say.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(if say.is_some() && !cfg!(windows) { Stdio::null() } else { Stdio::piped() });
        let child = &mut self
            .child
            .insert(spawn_owned(&mut cmd).map_err(|e| {
                super::health::log("spawn", &e.raw_os_error().unwrap_or_default().to_string());
                fail
            })?)
            .process;
        if let Some(text) = say {
            let pipe = child.stdin.take().ok_or(fail)?;
            #[cfg(windows)]
            let ready = child.stdout.take().ok_or(fail)?;
            let speaker = Arc::new(Mutex::new(self.child.take()));
            self.speaker = Some(speaker.clone());
            let (result, rx) = mpsc::channel();
            self.result = Some(rx);
            let playback = Playback {
                speaker,
                pipe,
                #[cfg(windows)]
                ready,
                bytes: text.as_bytes().to_vec(),
                result,
            };
            self.monitor.as_ref().ok_or(fail)?.requests.send(playback).map_err(|_| OUTPUT_CHANGED)?;
        } else {
            // Only permit microphone access after job assignment. EOF before that means parent death.
            #[cfg(windows)]
            child.stdin.take().ok_or(fail)?.write_all(&[1]).map_err(|_| fail)?;
            let out = child.stdout.take().ok_or(fail)?;
            let (tx, rx) = mpsc::sync_channel(64);
            #[cfg(not(windows))]
            if capture {
                let mut recorder = sb_core::quiet::command("/usr/bin/arecord");
                recorder
                    .args(["-q", "-t", "raw", "-f", "S16_LE", "-c", "1", "-r", "16000"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                let mic = self.recorder.insert(spawn_owned(&mut recorder).map_err(|e| {
                    super::health::log("recorder", &e.raw_os_error().unwrap_or_default().to_string());
                    "Can’t open arecord. Check that ALSA tools are installed."
                })?);
                let pcm = mic.process.stdout.take().ok_or(fail)?;
                let pipe = child.stdin.take().ok_or(fail)?;
                let status = tx.clone();
                super::health::log("default-pcm", "16000 1 0");
                std::thread::spawn(move || forward_pcm(pcm, pipe, status));
            } else {
                // Older continuous reads directly from ALSA and has no PCM monitor.
                let _ = tx.send("L".into());
            }
            self.result = Some(rx);
            #[cfg(not(windows))]
            std::thread::spawn(move || read_transcript(BufReader::new(out), legacy, tx));
            #[cfg(windows)]
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let value = line.trim();
                    if !value.is_empty() && tx.send(value.to_owned()).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<String> {
        if self.monitor.as_ref().is_some_and(|m| m.changed.load(Ordering::Acquire)) {
            return Some(format!("E{OUTPUT_CHANGED}"));
        }
        if let Some(rx) = &self.result {
            return match rx.try_recv() {
                Ok(line) if line.is_empty() => {
                    self.result = None;
                    None
                }
                Ok(line) => Some(line),
                Err(TryRecvError::Empty) => None,
                Err(_) if self.speaker.is_some() => {
                    Some("EPlayback stopped. Check the output and press Resume.".into())
                }
                Err(_) => Some("T6".into()),
            };
        }
        let status = self.speaker.as_ref()?.lock().unwrap().as_mut()?.process.try_wait().ok()??;
        if !status.success() {
            super::health::log("output-error", &status.code().unwrap_or_default().to_string());
        }
        Some(if status.success() { "D" } else { "EI couldn’t speak. You can still type." }.into())
    }

    pub fn stop(&mut self) {
        self.result = None;
        #[cfg(not(windows))]
        if let Some(mut mic) = self.recorder.take() {
            let _ = mic.process.kill();
            std::thread::spawn(move || {
                let _ = mic.process.wait();
            });
        }
        let speaker = self.speaker.take().and_then(|slot| slot.lock().unwrap().take());
        if let Some(mut child) = self.child.take().or(speaker) {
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
                    std::thread::spawn(move || {
                        let _ = input.write_all(data);
                    });
                }
                for _ in 0..60 {
                    if matches!(child.process.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let _ = child.process.kill();
                let _ = child.process.wait();
            }
        });
    }
}

#[test]
fn output_change_survives_hush_and_beats_a_pending_completion() {
    let (requests, _rx) = mpsc::channel();
    let (tx, result) = mpsc::channel();
    tx.send("D".to_owned()).unwrap();
    let mut audio = Audio::default();
    audio.monitor = Some(Monitor { requests, changed: Arc::new(AtomicBool::new(true)) });
    audio.result = Some(result);
    let expected = Some(format!("E{OUTPUT_CHANGED}"));
    assert_eq!(audio.poll(), expected);
    audio.hush();
    assert_eq!(audio.poll(), expected);
    audio.end_monitor();
    assert_eq!(audio.poll(), None);
}
