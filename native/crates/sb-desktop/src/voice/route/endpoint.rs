//! MMDevice on the call's monitor thread. Only copy the endpoint ID and
//! optional form factor out of COM. Never keep a device alive across reads.
use super::Output;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use windows_sys::core::GUID;

const ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const FORM_FACTOR: PropertyKey = PropertyKey { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

// PROPVARIANT header and space for its largest union member (count + pointer).
#[repr(C, align(8))]
#[derive(Default)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    // Read only the four bytes of a VT_UI4, even on 64-bit Windows.
    data: [u32; std::mem::size_of::<[usize; 2]>() / 4],
}

type Raw = *mut c_void;

#[repr(C)]
struct Unknown {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(Raw) -> u32,
}

#[repr(C)]
struct Enumerator {
    base: Unknown,
    enum_audio_endpoints: usize,
    get_default_audio_endpoint: unsafe extern "system" fn(Raw, i32, i32, *mut Raw) -> i32,
}

#[repr(C)]
struct Device {
    base: Unknown,
    activate: usize,
    open_property_store: unsafe extern "system" fn(Raw, u32, *mut Raw) -> i32,
    get_id: unsafe extern "system" fn(Raw, *mut *mut u16) -> i32,
}

#[repr(C)]
struct Store {
    base: Unknown,
    get_count: usize,
    get_at: usize,
    get_value: unsafe extern "system" fn(Raw, *const PropertyKey, *mut Variant) -> i32,
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Raw, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(class: *const GUID, outer: Raw, context: u32, iid: *const GUID, out: *mut Raw) -> i32;
    fn CoTaskMemFree(ptr: Raw);
    fn PropVariantClear(value: *mut Variant) -> i32;
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Interface<T>(NonNull<*const T>);
impl<T> Interface<T> {
    // The caller must request T's interface and transfer one owned reference.
    unsafe fn get(call: impl FnOnce(*mut Raw) -> i32) -> Option<Self> {
        let mut ptr = null_mut();
        if call(&mut ptr) < 0 {
            return None;
        }
        NonNull::new(ptr.cast()).map(Self)
    }

    fn raw(&self) -> Raw {
        self.0.as_ptr().cast()
    }

    fn methods(&self) -> &T {
        unsafe { &**self.0.as_ptr() }
    }
}

impl<T> Drop for Interface<T> {
    fn drop(&mut self) {
        // Every COM vtable starts with IUnknown.
        unsafe { ((**self.0.as_ptr().cast::<*const Unknown>()).release)(self.raw()) };
    }
}

fn known_factor(hr: i32, value: &Variant) -> Option<u32> {
    // VT_UI4. UnknownFormFactor (10) is not a change.
    if hr < 0 || value.vt != 19 {
        return None;
    }
    let factor = value.data[0];
    (factor < 10).then_some(factor)
}

#[test]
fn property_layout_and_unknown_readings() {
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!(size_of::<PropertyKey>(), 20);
    assert_eq!(offset_of!(Variant, data), 8);
    assert_eq!(align_of::<Variant>(), 8);
    assert_eq!(size_of::<Variant>(), if cfg!(target_pointer_width = "64") { 24 } else { 16 });
    let mut value = Variant::default();
    assert_eq!(known_factor(0, &value), None);
    value.vt = 19;
    value.data[0] = 3;
    assert_eq!(known_factor(-1, &value), None);
    assert_eq!(known_factor(0, &value), Some(3));
    value.data[0] = 10;
    assert_eq!(known_factor(0, &value), None);
}

fn form_factor(device: &Interface<Device>) -> Option<String> {
    unsafe {
        let store = Interface::<Store>::get(|out| (device.methods().open_property_store)(device.raw(), 0, out))?;
        let mut value = Variant::default();
        let hr = (store.methods().get_value)(store.raw(), &FORM_FACTOR, &mut value);
        let factor = known_factor(hr, &value);
        if PropVariantClear(&mut value) < 0 {
            return None;
        }
        factor.map(|v| v.to_string())
    }
}

pub(super) fn current() -> Option<Output> {
    // COINIT_MULTITHREADED, CLSCTX_INPROC_SERVER, eRender, eMultimedia.
    unsafe {
        if CoInitializeEx(null_mut(), 0) < 0 {
            return None;
        }
        let _apartment = Apartment;
        let devices =
            Interface::<Enumerator>::get(|out| CoCreateInstance(&ENUMERATOR, null_mut(), 1, &IID_ENUMERATOR, out))?;
        let device =
            Interface::<Device>::get(|out| (devices.methods().get_default_audio_endpoint)(devices.raw(), 0, 1, out))?;
        let mut id = null_mut();
        if (device.methods().get_id)(device.raw(), &mut id) < 0 || id.is_null() {
            return None;
        }
        let mut len = 0;
        while *id.add(len) != 0 {
            len += 1;
        }
        let name = String::from_utf16(std::slice::from_raw_parts(id, len));
        CoTaskMemFree(id.cast());
        let id = name.ok()?;
        (!id.is_empty()).then(|| Output { id, port: form_factor(&device) })
    }
}
