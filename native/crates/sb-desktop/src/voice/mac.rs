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
