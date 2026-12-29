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

#[cfg(any(windows, test))]
fn ready_in(rx: &Receiver<bool>, limit: Duration) -> bool {
    rx.recv_timeout(limit) == Ok(true)
}

#[test]
fn stalled_synthesis_has_a_separate_start_deadline() {
    let (tx, rx) = mpsc::channel();
    assert!(!ready_in(&rx, Duration::ZERO));
    tx.send(true).unwrap();
    assert!(ready_in(&rx, Duration::ZERO));
}

struct Playback {
    speaker: Speaker,
    expected: Option<String>,
    pipe: std::process::ChildStdin,
    #[cfg(windows)]
    ready: std::process::ChildStdout,
    #[cfg(windows)]
    controls: Receiver<bool>,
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
                    expected,
                    mut pipe,
                    bytes,
                    result,
                    #[cfg(windows)]
                    ready,
                    #[cfg(windows)]
                    controls,
                } = next;
                // Wait for synthesis setup before checking the route and releasing text.
                #[cfg(windows)]
                {
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let _ =
                            tx.send(matches!(BufReader::new(ready).lines().next(), Some(Ok(line)) if line == "ready"));
                    });
                    if !ready_in(&rx, Duration::from_secs(5)) {
                        let child = speaker.lock().unwrap().take();
                        drop(child); // closes stdout and releases the reader
                        let _ = result.send("EI couldn’t speak. You can still type.".into());
                        continue;
                    }
                }
                if speaker.lock().unwrap().is_none() {
                    continue;
                }
                checked = Instant::now();
                let output = route::current();
                let headset = output.as_ref().is_some_and(route::headset);
                let matched = expected.as_ref().is_some_and(|id| output.as_ref().is_some_and(|o| &o.id == id));
                if pin.changed(output) {
                    alarm.store(true, Ordering::Release);
                    return;
                }
                if speaker.lock().unwrap().is_none() {
                    continue;
                }
                if headset {
                    let _ = result.send("J".into());
                } else if matched {
                    let _ = result.send("G".into());
                }
                active = Some(speaker);
                std::thread::spawn(move || {
                    #[cfg(windows)]
                    let bytes = format!("{}\n", String::from_utf8_lossy(&bytes).replace(['\r', '\n'], " "));
                    #[cfg(windows)]
                    let bytes = bytes.as_bytes();
                    #[cfg(not(windows))]
                    let bytes = bytes.as_slice();
                    let ok = pipe.write_all(bytes).is_ok();
                    let _ = result.send(if ok {
                        String::new()
                    } else {
                        "EPlayback failed. Check the speakers and try again.".into()
                    });
                    #[cfg(windows)]
                    for pause in controls {
                        if pipe.write_all(if pause { b"P\n" } else { b"R\n" }).is_err() {
                            break;
                        }
                    }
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
    #[cfg(windows)]
    controls: Option<mpsc::Sender<bool>>,
    monitor: Option<Monitor>,
    #[cfg(not(windows))]
    recorder: Option<Arc<Mutex<Recorder>>>,
    result: Option<Receiver<String>>,
    input: Option<Receiver<String>>,
    #[cfg(windows)]
    cancel: Option<Arc<AtomicBool>>,
    fallback: bool,
    expected: Option<String>,
}

pub(super) struct OwnedChild {
    pub(super) process: Child,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        // Also cover an early return while acquiring the child's pipes.
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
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
        if ($env:SB_SLOW_SPEECH -eq '1') { $voice.Rate = -2 }
        $reader = [IO.StreamReader]::new([Console]::OpenStandardInput(), [Console]::InputEncoding)
        $prompt = $voice.SpeakAsync($reader.ReadLine())
        $next = $reader.ReadLineAsync()
        while (!$prompt.IsCompleted) {
            if ($next.Wait(30)) {
                if ($null -eq $next.Result) { break }
                if ($next.Result -eq 'P') { $voice.Pause() } else { $voice.Resume() }
                $next = $reader.ReadLineAsync()
            }
        }
        $voice.Dispose()
        "#
    } else {
        r#"
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $info = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
            Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1
        if (!$info) { [Console]::WriteLine('ENo English speech recognition is installed. You can still type.'); exit }
        function Write-Words($item) {
            $heard = $item.SourceEventArgs.Result
            if ($heard) {
                $prefix = if ($heard.Confidence -ge 0.65) { 'R' } else { 'W' }
                [Console]::WriteLine($prefix + ($heard.Text -replace '[\r\n]+',' '))
            }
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
            $inputPipe = [Console]::OpenStandardInput()
            [Console]::WriteLine('ready')
            $mode = $inputPipe.ReadByte()
            if ($mode -eq 1) {
                $pcm = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(16000, 'Sixteen', 'Mono')
                try { $ear.SetInputToAudioStream($inputPipe, $pcm) }
                catch { [Console]::WriteLine('U'); exit 1 }
                [Console]::WriteLine('C')
            } elseif ($mode -eq 2) {
                $ear.SetInputToDefaultAudioDevice()
            } else { exit 1 }
            $null = Register-ObjectEvent $ear SpeechHypothesized -SourceIdentifier partial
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
                    if ($item.SourceIdentifier -eq 'partial') {
                        [Console]::WriteLine('Q' + ($item.SourceEventArgs.Result.Text -replace '[\r\n]+',' '))
                    }
                    if ($item.SourceIdentifier -eq 'words') { Write-Words $item }
                }
                if ($finished) { Write-Fault $finished.SourceEventArgs.Error; break }
                $ticks = $ear.AudioPosition.Ticks
                if ($ticks -gt $last) {
                    $last = $ticks
                    [Console]::WriteLine('A')
                }
                if ($ear.AudioState -eq 'Speech') {
                    if ($ear.AudioLevel -ge 45) { [Console]::WriteLine('Y') }
                    else { [Console]::WriteLine('V') }
                } else { [Console]::WriteLine('N') }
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
            if ($inputPipe) { $inputPipe.Dispose() }
            $ear.Dispose()
        }
        "#
    };
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("$ErrorActionPreference='Stop'; [void][Reflection.Assembly]::Load('System.Speech, Version=4.0.0.0, Culture=neutral, PublicKeyToken=31bf3856ad364e35'); {script}"));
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
    assert!(ready < script.find("SpeakAsync($reader.ReadLine())").unwrap());
}

#[cfg(all(test, windows))]
#[test]
fn speech_uses_the_local_default_input_and_handles_disconnect() {
    let cmd = command(false).unwrap();
    let script = cmd.get_args().last().unwrap().to_string_lossy();
    assert!(script.contains("SetInputToDefaultAudioDevice") && script.contains("AudioPosition.Ticks"));
    assert!(script.find("ReadByte()").unwrap() < script.find("SetInputToDefaultAudioDevice").unwrap());
    assert!(script.contains("RecognizeMode]::Multiple"));
    assert!(!script.contains("Add-Type"));
    assert!(script.find("WriteLine('ready')").unwrap() < script.find("ReadByte()").unwrap());
    assert!(script.contains("SetInputToAudioStream") && script.contains("$mode -eq 1"));
    assert!(script.contains("if ($heard.Confidence -ge 0.65) { 'R' } else { 'W' }"));
    assert!(script.contains("SpeechHypothesized") && script.contains("WriteLine('Q'"));
    assert!(script.contains("AudioLevel") && script.contains("WriteLine('C')"));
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
fn activity(bytes: &[u8], floor: &mut f64) -> &'static str {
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
    if level >= 0.10 && level > *floor * 1.5 {
        "Y"
    } else if level > (1.5 * *floor).max(0.003) {
        "V"
    } else {
        "N"
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn silent_buffers_do_not_extend_the_turn() {
    let mut floor = 0.001;
    assert_eq!(activity(&[0; 3200], &mut floor), "N");
    assert_eq!(activity(&[0, 32, 0, 224], &mut floor), "Y");
    assert_eq!(activity(&[0; 3200], &mut floor), "N");
}

#[cfg(not(windows))]
fn forward_pcm(mut pcm: impl std::io::Read, mut pipe: impl Write, status: mpsc::SyncSender<String>) {
    let mut bytes = [0; 3200];
    let mut floor = 0.001;
    let mut filled = 0;
    loop {
        match pcm.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        if filled < bytes.len() {
            continue;
        }
        filled = 0;
        if pipe.write_all(&bytes).is_err() {
            break;
        }
        if status.send("A".into()).is_err() {
            return;
        }
        if status.send(activity(&bytes, &mut floor).into()).is_err() {
            return;
        }
    }
    // Block dispatch before closing stdin. PocketSphinx may deliver its
    // final words only when it sees EOF.
    if status.send("P".into()).is_ok() && filled >= 2 {
        let _ = pipe.write_all(&bytes[..filled - filled % 2]);
    }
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
    let mut input = vec![0; 3200];
    input.extend([1, 2, 3, 4, 5]);
    forward_pcm(&input[..], &mut sent, tx.clone());
    assert_eq!(sent, input[..3204]);
    read_transcript(&br#"{"t":"last words"}"#[..], false, tx);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["A", "N", "P", "Rlast words", "T5"]);
}

#[cfg(not(windows))]
#[derive(Default)]
struct Recorder {
    closed: bool,
    child: Option<OwnedChild>,
}

#[cfg(not(windows))]
fn record(slot: Arc<Mutex<Recorder>>, pipe: std::process::ChildStdin, tx: mpsc::SyncSender<String>, fallback: bool) {
    #[cfg(target_os = "linux")]
    let source = if fallback { None } else { route::echo_source() };
    #[cfg(not(target_os = "linux"))]
    let source: Option<(String, String)> = None;
    let mut cmd = if let Some((name, _)) = &source {
        let mut cmd = sb_core::quiet::command("/usr/bin/parecord");
        cmd.args(["--raw", "--no-move", "--format=s16le", "--channels=1", "--rate=16000", "--latency-msec=50"])
            .arg(format!("--device={name}"));
        cmd
    } else {
        let mut cmd = sb_core::quiet::command("/usr/bin/arecord");
        cmd.args(["-q", "-t", "raw", "-f", "S16_LE", "-c", "1", "-r", "16000"]);
        cmd
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut state = slot.lock().unwrap();
    if state.closed {
        return;
    }
    let Ok(mut mic) = spawn_owned(&mut cmd) else {
        drop(state);
        if source.is_some() {
            let _ = tx.send("U".into());
        } else {
            let _ = tx.send("ECan’t open arecord. Check that ALSA tools are installed.".into());
        }
        return;
    };
    let pcm = mic.process.stdout.take();
    state.child = Some(mic);
    drop(state);
    if let Some(pcm) = pcm {
        if let Some((_, sink)) = source {
            let _ = tx.send(format!("C{sink}"));
        }
        super::health::log("default-pcm", "16000 1 0");
        forward_pcm(pcm, pipe, tx);
    }
}

impl Audio {
    pub fn begin(&mut self) {
        self.stop();
        self.fallback = false;
        self.monitor = Some(Monitor::begin());
    }

    pub fn using_fallback(&self) -> bool {
        self.fallback
    }

    pub fn fallback(&mut self) {
        self.fallback = true;
    }

    pub fn end_monitor(&mut self) {
        self.monitor = None;
    }

    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        self.start_at_rate(say, false)
    }

    pub fn start_at_rate(&mut self, say: Option<&str>, slower: bool) -> Result<(), &'static str> {
        if say.is_some() {
            self.hush();
        } else {
            self.mute();
        }
        let started = self.open(say, slower);
        if started.is_err() {
            self.stop();
        }
        started
    }

    fn open(&mut self, say: Option<&str>, slower: bool) -> Result<(), &'static str> {
        let mut cmd = command(say.is_some())?;
        if slower && say.is_some() {
            #[cfg(windows)]
            cmd.env("SB_SLOW_SPEECH", "1");
            #[cfg(not(windows))]
            cmd.args(["-s", "135"]);
        }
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
        let mut owned = spawn_owned(&mut cmd).map_err(|e| {
            super::health::log("spawn", &e.raw_os_error().unwrap_or_default().to_string());
            fail
        })?;
        if let Some(text) = say {
            let speaker = Arc::new(Mutex::new(None));
            let child = &mut owned.process;
            let pipe = child.stdin.take().ok_or(fail)?;
            #[cfg(windows)]
            let ready = child.stdout.take().ok_or(fail)?;
            *speaker.lock().unwrap() = Some(owned);
            self.speaker = Some(speaker.clone());
            let (result, rx) = mpsc::channel();
            self.result = Some(rx);
            #[cfg(windows)]
            let controls = {
                let (tx, rx) = mpsc::channel();
                self.controls = Some(tx);
                rx
            };
            let playback = Playback {
                #[cfg(windows)]
                controls,
                speaker,
                expected: self.expected.clone(),
                pipe,
                #[cfg(windows)]
                ready,
                bytes: text.as_bytes().to_vec(),
                result,
            };
            self.monitor.as_ref().ok_or(fail)?.requests.send(playback).map_err(|_| OUTPUT_CHANGED)?;
        } else {
            let child = &mut self.child.insert(owned).process;
            // Only permit microphone access after job assignment. EOF before that means parent death.
            #[cfg(windows)]
            let mut capture_pipe = Some(child.stdin.take().ok_or(fail)?);
            let out = child.stdout.take().ok_or(fail)?;
            let (tx, rx) = mpsc::sync_channel(64);
            #[cfg(not(windows))]
            if capture {
                let pipe = child.stdin.take().ok_or(fail)?;
                let status = tx.clone();
                let recorder = Arc::new(Mutex::new(Recorder::default()));
                self.recorder = Some(recorder.clone());
                let fallback = self.fallback;
                std::thread::spawn(move || record(recorder, pipe, status, fallback));
            } else {
                // Older continuous reads directly from ALSA and has no PCM monitor.
                let _ = tx.send("L".into());
            }
            self.input = Some(rx);
            #[cfg(not(windows))]
            std::thread::spawn(move || read_transcript(BufReader::new(out), legacy, tx));
            #[cfg(windows)]
            let (cancel, fallback) = {
                let cancel = Arc::new(AtomicBool::new(false));
                self.cancel = Some(cancel.clone());
                (cancel, self.fallback)
            };
            #[cfg(windows)]
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let value = line.trim();
                    if value == "ready" {
                        if let Some(pipe) = capture_pipe.take() {
                            let flag = cancel.clone();
                            let status = tx.clone();
                            std::thread::spawn(move || super::communications::feed(pipe, flag, status, fallback));
                        }
                        continue;
                    }
                    if !value.is_empty() && tx.send(value.to_owned()).is_err() {
                        break;
                    }
                }
                cancel.store(true, Ordering::Release);
                let _ = tx.send("T6".into());
            });
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<String> {
        if self.monitor.as_ref().is_some_and(|m| m.changed.load(Ordering::Acquire)) {
            return Some(format!("E{OUTPUT_CHANGED}"));
        }
        // Route evidence is queued before audio is released. Apply it before
        // classifying microphone events that arrived in the same tick.
        if let Some(rx) = &self.result {
            match rx.try_recv() {
                Ok(line) if line.is_empty() => {
                    self.result = None;
                }
                Ok(line) => return Some(line),
                Err(TryRecvError::Empty) => {}
                Err(_) if self.speaker.is_some() => {
                    return Some("EPlayback stopped. Check the output and press Resume.".into());
                }
                Err(_) => return Some("T6".into()),
            };
        }
        if let Some(rx) = &self.input {
            match rx.try_recv() {
                Ok(line) => {
                    if line == "U" {
                        self.fallback = true;
                    }
                    if let Some(sink) = line.strip_prefix('C').filter(|name| !name.is_empty()) {
                        self.expected = Some(sink.to_owned());
                        return Some("C".into());
                    }
                    return Some(line);
                }
                Err(TryRecvError::Disconnected) => return Some("T6".into()),
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.result.is_some() {
            return None;
        }
        let status = match self.speaker.as_ref()?.lock().unwrap().as_mut()?.process.try_wait() {
            Ok(status) => status?,
            Err(_) => return Some("EPlayback stopped. Check the output and press Resume.".into()),
        };
        if !status.success() {
            super::health::log("output-error", &status.code().unwrap_or_default().to_string());
        }
        Some(if status.success() { "D" } else { "EI couldn’t speak. You can still type." }.into())
    }

    pub fn stop(&mut self) {
        self.mute();
        self.hush();
    }

    pub fn mute(&mut self) {
        #[cfg(windows)]
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.expected = None;
        self.input = None;
        #[cfg(not(windows))]
        if let Some(slot) = self.recorder.take() {
            let mut recorder = slot.lock().unwrap();
            recorder.closed = true;
            let mic = recorder.child.take();
            drop(recorder);
            Self::retire(mic);
        }
        Self::retire(self.child.take());
    }

    pub fn duck(&mut self, pause: bool) {
        #[cfg(windows)]
        if let Some(tx) = &self.controls {
            let _ = tx.send(pause);
        }
        #[cfg(not(windows))]
        if let Some(slot) = &self.speaker
            && let Some(child) = slot.lock().unwrap().as_mut()
            && matches!(child.process.try_wait(), Ok(None))
        {
            // The lock keeps the owned child from being reaped and its pid reused.
            let signal = if pause { libc::SIGSTOP } else { libc::SIGCONT };
            unsafe { libc::kill(child.process.id() as libc::pid_t, signal) };
        }
    }

    pub fn hush(&mut self) {
        #[cfg(windows)]
        {
            self.controls = None;
        }
        self.result = None;
        Self::retire(self.speaker.take().and_then(|slot| slot.lock().unwrap().take()));
    }

    fn retire(child: Option<OwnedChild>) {
        if let Some(mut child) = child {
            let _ = child.process.kill();
            std::thread::spawn(move || {
                let _ = child.process.wait();
            });
        }
    }
}

impl Audio {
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

#[test]
fn interruption_preserves_the_final_phrase_and_mute_preserves_the_speaker() {
    let mut audio = Audio::default();
    let (mic, rx) = mpsc::sync_channel(8);
    audio.input = Some(rx);
    let (speaker, result) = mpsc::channel();
    audio.result = Some(result);
    speaker.send("D".into()).unwrap();
    audio.hush();
    mic.send("Rkeep this".into()).unwrap();
    assert_eq!(audio.poll().as_deref(), Some("Rkeep this"));
    assert_eq!(audio.poll(), None);
    let (speaker, result) = mpsc::channel();
    audio.result = Some(result);
    audio.mute();
    assert!(mic.send("Rstale".into()).is_err());
    speaker.send("D".into()).unwrap();
    assert_eq!(audio.poll().as_deref(), Some("D"));
    audio.stop();
    assert!(speaker.send("D".into()).is_err());
}

#[test]
fn failed_capture_retires_its_route_and_uses_default_input() {
    let mut audio = Audio::default();
    let (mic, rx) = mpsc::sync_channel(4);
    audio.input = Some(rx);
    mic.send("Cvirtual".into()).unwrap();
    assert_eq!(audio.poll().as_deref(), Some("C"));
    assert_eq!(audio.expected.as_deref(), Some("virtual"));
    mic.send("U".into()).unwrap();
    assert_eq!(audio.poll().as_deref(), Some("U"));
    audio.stop();
    assert!(audio.expected.is_none());
    assert!(audio.using_fallback());
}

#[test]
fn route_precedes_the_first_interruption_but_completion_does_not() {
    let mut audio = Audio::default();
    let (mic, rx) = mpsc::sync_channel(2);
    audio.input = Some(rx);
    let (speaker, result) = mpsc::channel();
    audio.result = Some(result);
    speaker.send("J".into()).unwrap();
    speaker.send(String::new()).unwrap();
    mic.send("Rstop the tests".into()).unwrap();
    assert_eq!(audio.poll().as_deref(), Some("J"));
    assert_eq!(audio.poll().as_deref(), Some("Rstop the tests"));
    assert_eq!(audio.poll(), None);
}
