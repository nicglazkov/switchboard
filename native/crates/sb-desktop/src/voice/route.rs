//! One output identity per call. Missing observations are not transitions.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Output {
    pub(super) id: String,
    port: Option<String>,
}

#[derive(Default)]
pub(super) struct Pin(Option<Output>);

impl Pin {
    pub(super) fn changed(&mut self, current: Option<Output>) -> bool {
        let Some(current) = current else { return false };
        let Some(first) = &mut self.0 else {
            self.0 = Some(current);
            return false;
        };
        if first.id != current.id {
            return true;
        }
        if let Some(port) = current.port {
            if let Some(initial) = &first.port {
                return initial != &port;
            }
            first.port = Some(port);
        }
        false
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn value(s: &str) -> Option<&str> {
    let s = s.trim();
    (!s.is_empty() && !s.chars().any(char::is_control) && !matches!(s, "n/a" | "(null)" | "unknown")).then_some(s)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pulse(default: &str, sinks: &str) -> Option<Output> {
    let name = value(default)?;
    let mut selected = false;
    let mut port = None;
    for line in sinks.lines() {
        if line.starts_with("Sink #") {
            selected = false;
        } else if let Some(id) = line.trim().strip_prefix("Name:") {
            selected = id.trim() == name;
        } else if selected && let Some(active) = line.trim().strip_prefix("Active Port:") {
            port = value(active).map(str::to_owned);
            break;
        }
    }
    Some(Output { id: name.into(), port })
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn wireplumber(text: &str) -> Option<Output> {
    let property = |key: &str| {
        text.lines().find_map(|line| {
            let (name, raw) = line.trim().trim_start_matches('*').trim_start().split_once('=')?;
            if name.trim() != key {
                return None;
            }
            value(raw.trim().strip_prefix('"')?.strip_suffix('"')?).map(str::to_owned)
        })
    };
    // Object numbers can change after a daemon restart. Use the sink name.
    Some(Output { id: property("node.name")?, port: property("active.port") })
}

#[cfg(target_os = "linux")]
pub(super) fn current() -> Option<Output> {
    use std::path::PathBuf;

    fn tool(name: &str) -> Option<PathBuf> {
        ["/usr/bin", "/usr/local/bin"].iter().map(|dir| PathBuf::from(dir).join(name)).find(|p| p.is_file())
    }

    if let Some(path) = tool("pactl") {
        let name = read(&path, &["get-default-sink"])?;
        let sinks = read(&path, &["list", "sinks"]).unwrap_or_default();
        pulse(&name, &sinks)
    } else {
        wireplumber(&read(&tool("wpctl")?, &["inspect", "@DEFAULT_AUDIO_SINK@"])?)
    }
}

#[cfg(target_os = "linux")]
fn read(path: &std::path::Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut cmd = sb_core::quiet::command(path);
    cmd.args(args).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
    let mut child = super::system::spawn_owned(&mut cmd).ok()?;
    let out = child.process.stdout.take()?;
    // Drain large sink lists while the command runs. A stalled audio daemon
    // must not hold the next sentence or the monitor indefinitely.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let result = out.take(1024 * 1024).read_to_string(&mut text);
        let _ = tx.send(result.map(|_| text));
    });
    let deadline = Instant::now() + Duration::from_millis(100);
    let result = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    if let Ok(Ok(text)) = result {
        loop {
            match child.process.try_wait() {
                Ok(Some(status)) => return status.success().then_some(text),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(1)),
                _ => break,
            }
        }
    }
    let _ = child.process.kill();
    let _ = child.process.wait();
    None
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn current() -> Option<Output> {
    None
}

#[cfg(windows)]
pub(super) fn current() -> Option<Output> {
    endpoint::current()
}

#[cfg(windows)]
mod endpoint;

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(super) fn headset(output: &Output) -> bool {
    // Windows EndpointFormFactor Headphones (3) and Headset (5).
    match output.port.as_deref() {
        Some("3" | "5") => cfg!(windows),
        Some("analog-output-headphones" | "analog-output-headset" | "headphones-output" | "headset-output") => {
            cfg!(target_os = "linux")
        }
        _ => false,
    }
}

#[cfg(any(test, target_os = "linux"))]
fn echo_pair(source: &str, sink: &str, sources: &str, sinks: &str) -> bool {
    // Only use a selected echo-cancel pair, never switch the system defaults.
    let Some(source) = value(source) else { return false };
    let Some(sink) = value(sink) else { return false };
    fn filter<'a>(list: &'a str, header: &str, name: &str) -> Option<&'a str> {
        list.split(header).skip(1).find(|block| block.lines().any(|l| l.trim().strip_prefix("Name: ") == Some(name)))
    }
    let Some(input) = filter(sources, "Source #", source) else { return false };
    let Some(output) = filter(sinks, "Sink #", sink) else { return false };
    let owner = |block: &str| block.lines().find_map(|l| l.trim().strip_prefix("Owner Module: ")?.parse::<u32>().ok());
    let pulse = |block: &str| block.lines().any(|l| l.trim() == "Driver: module-echo-cancel.c");
    if pulse(input) && pulse(output) {
        return owner(input).is_some() && owner(input) == owner(output);
    }
    // PipeWire's Pulse server reports PipeWire as the driver for both nodes.
    let virtual_node = |block: &str| {
        block.contains("Driver: PipeWire")
            && (block.contains("node.virtual = \"true\"") || block.contains("device.class = \"filter\""))
    };
    virtual_node(input)
        && virtual_node(output)
        && matches!(
            (source, sink),
            ("echo-cancel-source", "echo-cancel-sink")
                | ("echo_cancel_source", "echo_cancel_sink")
                | ("echoCancel_source", "echoCancel_sink")
        )
}

#[cfg(target_os = "linux")]
pub(super) fn echo_source() -> Option<(String, String)> {
    let path = std::path::Path::new("/usr/bin/pactl");
    let source = read(path, &["get-default-source"])?;
    let sink = read(path, &["get-default-sink"])?;
    let sources = read(path, &["list", "sources"])?;
    let sinks = read(path, &["list", "sinks"])?;
    echo_pair(&source, &sink, &sources, &sinks).then(|| (source.trim().into(), sink.trim().into()))
}

#[test]
fn unknown_ports_and_unmatched_virtual_devices_are_not_protected() {
    assert!(!headset(&Output { id: "headphones".into(), port: None }));
    assert!(!headset(&Output { id: "usb".into(), port: Some("1".into()) }));
    assert_eq!(headset(&Output { id: "usb".into(), port: Some("5".into()) }), cfg!(windows));
    assert_eq!(
        headset(&Output { id: "usb".into(), port: Some("analog-output-headphones".into()) }),
        cfg!(target_os = "linux")
    );
    let input = "Source #1\nName: mic\nDriver: module-echo-cancel.c\nOwner Module: 8";
    let output = "Sink #2\nName: out\nDriver: module-echo-cancel.c\nOwner Module: 8";
    assert!(echo_pair("mic", "out", input, output));
    assert!(!echo_pair("mic", "out", input, &output.replace('8', "9")));
    assert!(!echo_pair("mic", "speakers", input, output));
    let input = "Source #1\nName: echo-cancel-source\nDriver: PipeWire\nnode.virtual = \"true\"";
    let output = "Sink #2\nName: echo-cancel-sink\nDriver: PipeWire\nnode.virtual = \"true\"";
    assert!(echo_pair("echo-cancel-source", "echo-cancel-sink", input, output));
    assert!(!echo_pair("echo-cancel-source", "echo-cancel-sink", input, ""));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(id: &str, factor: Option<&str>) -> Option<Output> {
        Some(Output { id: id.into(), port: factor.map(str::to_owned) })
    }

    #[test]
    fn unknown_never_pauses_or_replaces_the_pin() {
        let mut call = Pin::default();
        assert!(!call.changed(None));
        assert!(!call.changed(endpoint("usb", None)));
        assert!(!call.changed(endpoint("usb", Some("3"))));
        assert!(!call.changed(None));
        assert!(!call.changed(endpoint("usb", None)));
        assert!(call.changed(endpoint("usb", Some("1"))));
        assert!(call.changed(endpoint("internal", None)));
    }

    #[test]
    fn speakers_are_fine_at_start_and_after_explicit_resume() {
        let mut first = Pin::default();
        assert!(!first.changed(endpoint("headset", Some("5"))));
        assert!(first.changed(endpoint("speakers", Some("1"))));
        assert!(first.changed(endpoint("speakers", Some("1"))));
        let mut resumed = Pin::default();
        for _ in 0..3 {
            assert!(!resumed.changed(endpoint("speakers", Some("1"))));
        }
        assert!(resumed.changed(endpoint("hdmi", Some("1"))));
    }

    #[test]
    fn pulse_only_uses_the_default_sinks_active_port() {
        let name = "alsa_output.pci-0000_00_1f.3.analog-stereo";
        let sinks = r#"Sink #42
        State: RUNNING
        Name: alsa_output.pci-0000_00_1f.3.analog-stereo
        Ports:
                analog-output-speaker: Speakers (type: Speaker, priority: 10000, not available)
                analog-output-headphones: Headphones (type: Headphones, priority: 9900, available)
        Active Port: analog-output-headphones
        Formats:
                pcm
Sink #48
        Name: alsa_output.usb-DAC.stereo
        Active Port: analog-output-speaker
"#;
        let mut call = Pin::default();
        let initial = pulse(&format!("{name}\n"), sinks);
        assert_eq!(initial, endpoint(name, Some("analog-output-headphones")));
        assert!(!call.changed(initial));
        assert!(!call.changed(pulse(name, "")));
        assert!(!call.changed(pulse(name, &sinks.replace("analog-output-speaker", "lineout"))));
        assert!(call.changed(pulse(name, &sinks.replace("analog-output-headphones", "analog-output-speaker"))));
        assert!(call.changed(pulse("alsa_output.usb-DAC.stereo", sinks)));
        assert_eq!(pulse("\n", sinks), None);
    }

    #[test]
    fn wpctl_uses_node_name_even_when_the_object_is_renumbered() {
        let text = r#"id 52, type PipeWire:Interface:Node
  * media.class = "Audio/Sink"
  * node.description = "Built-in Audio Analog Stereo"
  * node.name = "alsa_output.pci-0000_00_1f.3.analog-stereo"
    object.serial = "71"
"#;
        let mut call = Pin::default();
        assert_eq!(wireplumber(text), endpoint("alsa_output.pci-0000_00_1f.3.analog-stereo", None));
        assert!(!call.changed(wireplumber(text)));
        assert!(!call.changed(wireplumber(&text.replace("52", "70"))));
        assert!(call.changed(wireplumber(&text.replace("analog-stereo", "hdmi-stereo"))));
        assert_eq!(wireplumber("Object not found"), None);
        assert_eq!(wireplumber("node.name = \"\""), None);
    }
}
