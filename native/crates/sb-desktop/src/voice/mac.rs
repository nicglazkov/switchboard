//! GPUI invokes these on the main thread. The SDK shim owns the Objective-C
//! blocks and audio objects, including callbacks after the window closes.
#![allow(unexpected_cfgs)]
use objc::{msg_send, runtime::Class, sel, sel_impl};
use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn SBVoiceClass() -> *const Class;
}

#[derive(Default)]
pub(super) struct Audio {
    _kept: (), // (made the same way as the other systems' one, which has fields)
}

impl Audio {
    pub fn begin(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, begin];
        }
    }

    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        self.start_at_rate(say, false)
    }

    pub fn start_at_rate(&mut self, say: Option<&str>, slower: bool) -> Result<(), &'static str> {
        unsafe {
            let class = SBVoiceClass();
            if let Some(text) = say {
                let s = CString::new(text).map_err(|_| "I couldn’t read that aloud.")?;
                let slow = i32::from(slower);
                let _: () = msg_send![class, speak: s.as_ptr() slower: slow];
            } else {
                let _: () = msg_send![class, listen];
            }
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<String> {
        unsafe {
            let class = SBVoiceClass();
            let value: *const c_char = msg_send![class, poll];
            if value.is_null() { None } else { Some(CStr::from_ptr(value).to_string_lossy().into_owned()) }
        }
    }

    pub fn stop(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, stop];
        }
    }
}

impl Audio {
    pub fn cue(&mut self, data: &'static [u8]) {
        unsafe {
            let class = SBVoiceClass();
            let bytes = data.as_ptr() as *const std::ffi::c_void;
            let _: () = msg_send![class, cue: bytes length: data.len()];
        }
    }

    pub fn learn_echo(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, learnEcho];
        }
    }

    pub fn duck(&mut self, on: bool) {
        unsafe {
            let class = SBVoiceClass();
            if on {
                let _: () = msg_send![class, duck];
            } else {
                let _: () = msg_send![class, restore];
            }
        }
    }

    pub fn mute(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, mute];
        }
    }

    pub fn hush(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, hush];
        }
    }

    pub fn seal(&mut self) {
        unsafe {
            let class = SBVoiceClass();
            let _: () = msg_send![class, seal];
        }
    }
}

#[test]
fn output_changes_require_a_click_except_for_bluetooth_startup() {
    unsafe extern "C" {
        fn SBVoiceRouteAllowed(route: u64, current: u64, starting: i32, transport: u32) -> i32;
    }
    let bluetooth = u32::from_be_bytes(*b"blue");
    let headphones = (7_u64 << 32) | 1;
    let speaker = (8_u64 << 32) | 1;
    let allowed = |old, new, starting, transport| unsafe { SBVoiceRouteAllowed(old, new, starting, transport) != 0 };
    assert!(allowed(headphones, headphones, 0, 0));
    assert!(!allowed(0, 0, 1, bluetooth));
    assert!(!allowed(headphones, 0, 1, bluetooth));
    assert!(!allowed(headphones, speaker, 1, bluetooth));
    assert!(!allowed(headphones, headphones + 1, 0, bluetooth));
    assert!(!allowed(headphones, headphones + 1, 1, 0));
    assert!(allowed(headphones, headphones + 1, 1, bluetooth));
}

#[test]
fn output_is_pinned_and_mute_cannot_consume_a_pause() {
    let source = include_str!("speech.m");
    assert_eq!(source.matches("route = outputRoute();").count(), 1);
    assert!(source.contains("if (AudioObjectHasProperty(device, &key)) return 0;"));
    assert!(source.contains("if (!events.count) return paused.UTF8String;"));
    assert!(source.contains("if (ducked && [self checkOutput]) [speaker continueSpeaking]"));
    let (_, speak) = source.split_once("+ (void)speak:").unwrap();
    assert!(speak.split_once("[speaker speakUtterance:").unwrap().0.contains("if (![self checkOutput]) return;"));
}

#[test]
fn pending_words_are_available_before_input_restart_or_mute() {
    let source = include_str!("speech.m");
    let poll = source.split_once("+ (const char *)poll").unwrap().1.split_once("+ (void)cue:").unwrap().0;
    let before_wait = poll.split_once("if (settling) return NULL;").unwrap().0;
    assert!(before_wait.contains(r#"settling || [events.firstObject hasPrefix:@"T"]"#));
    assert!(before_wait.contains("return revision(event);"));
    assert!(before_wait.contains("return state.UTF8String;"));
    assert!(source.contains(r#"if ([input setVoiceProcessingEnabled:YES error:NULL]) [self emit:@"C"]"#));
    let mute = source.split_once("+ (void)mute").unwrap().1.split_once("+ (void)seal").unwrap().0;
    assert!(mute.split_once("[events indexesOfObjectsPassingTest:").unwrap().0.contains("if (paused) return;"));
}
