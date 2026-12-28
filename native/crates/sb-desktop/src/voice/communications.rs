//! All Windows audio objects live on one worker, including their destruction.
use super::pcm::{Converter, subtype, usable_packet, use_calls};
use std::io::Write;
use std::process::ChildStdin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use windows::{
    Media::{
        AudioProcessing,
        Capture::MediaCategory,
        Devices::{AudioDeviceRole, MediaDevice},
        Effects::{AudioEffectType, AudioEffectsManager},
    },
    Win32::{
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

struct Running(IAudioClient2);
impl Drop for Running {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Stop();
        }
    }
}

struct Mix(*mut WAVEFORMATEX);
impl Drop for Mix {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

impl Mix {
    fn converter(&self) -> Option<Converter> {
        let fmt = unsafe { self.0.as_ref()? };
        let mut tag = fmt.wFormatTag;
        if tag == 0xfffe {
            if fmt.cbSize < 22 {
                return None;
            }
            // KSDATAFORMAT_SUBTYPE_PCM or IEEE_FLOAT in WAVEFORMATEXTENSIBLE.
            let guid = unsafe { self.0.cast::<u8>().add(24).cast::<[u8; 16]>().read_unaligned() };
            tag = subtype(guid)?;
        }
        Converter::new(fmt.nSamplesPerSec, fmt.nChannels, fmt.wBitsPerSample, tag, fmt.nBlockAlign)
    }
}

fn effect() -> Option<(String, bool)> {
    let id = MediaDevice::GetDefaultAudioCaptureId(AudioDeviceRole::Default).ok()?;
    let manager = AudioEffectsManager::CreateAudioCaptureEffectsManagerWithMode(
        &id,
        MediaCategory::Communications,
        AudioProcessing::Default,
    )
    .ok()?;
    let list = manager.GetAudioCaptureEffects().ok()?;
    for i in 0..list.Size().ok()? {
        if list.GetAt(i).ok()?.AudioEffectType().ok()? == AudioEffectType::AcousticEchoCancellation {
            return Some((id.to_string_lossy(), true));
        }
    }
    Some((id.to_string_lossy(), false))
}

pub(super) fn feed(mut pipe: ChildStdin, cancel: Arc<AtomicBool>, status: mpsc::SyncSender<String>, fallback: bool) {
    let apartment =
        if fallback { None } else { unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok().map(|_| Apartment) };
    let Some((id, true)) = apartment.as_ref().and_then(|_| effect()) else {
        if !cancel.load(Ordering::Acquire) {
            let _ = pipe.write_all(&[2]);
        }
        return;
    };
    // Hold stdin open on setup failure until the fallback event is queued.
    let mut pending = Some(pipe);
    // Keep the writer alive through the fault notification, even on a gap.
    let mut writer = None;
    let failed = capture(id, &mut pending, &cancel, &mut writer).is_none();
    drop(apartment);
    if failed && !cancel.load(Ordering::Acquire) {
        let _ = status.send("U".into());
    }
}

fn capture(
    id: String,
    pending: &mut Option<ChildStdin>,
    cancel: &AtomicBool,
    writer: &mut Option<mpsc::SyncSender<Vec<u8>>>,
) -> Option<()> {
    if cancel.load(Ordering::Acquire) {
        return Some(());
    }
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = devices.GetDefaultAudioEndpoint(eCapture, eMultimedia).ok()?;
        let name = device.GetId().ok()?;
        if name.0.is_null() {
            return None;
        }
        let endpoint = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        if !use_calls(&id, &endpoint.ok()?, true) {
            return None;
        }
        let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None).ok()?;
        client
            .SetClientProperties(&AudioClientProperties {
                cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                eCategory: AudioCategory_Communications,
                ..Default::default()
            })
            .ok()?;
        let mix = Mix(client.GetMixFormat().ok()?);
        let mut converter = mix.converter()?;
        let align = usize::from((*mix.0).nBlockAlign);
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, mix.0, None).ok()?;
        let reader: IAudioCaptureClient = client.GetService().ok()?;
        if cancel.load(Ordering::Acquire) {
            return Some(());
        }
        client.Start().ok()?;
        let _running = Running(client);
        // A wedged recognizer must never hold the capture device. On overflow
        // abandon this input generation instead of skipping part of a request.
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(32);
        *writer = Some(tx.clone());
        let mut pipe = pending.take()?;
        std::thread::spawn(move || {
            if pipe.write_all(&[1]).is_ok() {
                for bytes in rx {
                    if pipe.write_all(&bytes).is_err() {
                        break;
                    }
                }
            }
        });
        let mut started = false;
        let mut checked = Instant::now();
        while !cancel.load(Ordering::Acquire) {
            if checked.elapsed() >= Duration::from_secs(1) {
                if !matches!(effect(), Some((current, true)) if current == id) {
                    return None;
                }
                checked = Instant::now();
            }
            if reader.GetNextPacketSize().ok()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None).ok()?;
            let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            if !usable_packet(started, frames, gap) {
                if frames != 0 {
                    let _ = reader.ReleaseBuffer(frames);
                }
                return None;
            }
            // AUDCLNT_S_BUFFER_EMPTY has no buffer to release.
            if frames == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            started = true;
            let len = frames as usize * align;
            let bytes = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                Some(vec![0; len])
            } else if data.is_null() {
                None
            } else {
                Some(std::slice::from_raw_parts(data, len).to_vec())
            };
            reader.ReleaseBuffer(frames).ok()?;
            let output = converter.convert(&bytes?);
            if !output.is_empty() {
                tx.try_send(output).ok()?;
            }
        }
        Some(())
    }
}
