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
    pub fn start(&mut self, say: Option<&str>) -> Result<(), &'static str> {
        unsafe {
            let class = SBVoiceClass();
            if let Some(text) = say {
                let s = CString::new(text).map_err(|_| "I couldn’t read that aloud.")?;
                let _: () = msg_send![class, speak: s.as_ptr()];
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
