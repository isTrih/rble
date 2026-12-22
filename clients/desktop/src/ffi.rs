//! See include/Rble.h. All borrowed pointers live only for a single FFI call.
#[cfg(target_os = "macos")]
use crate::emoji::Renderer;
use crate::{Configuration, Desktop};
use std::{
    ffi::{CStr, c_char},
    path::PathBuf,
    slice,
    sync::Mutex,
};
use zeroize::Zeroizing;

type Callback = extern "C" fn(*const u8, usize);
static APPLICATION: Mutex<Option<Desktop>> = Mutex::new(None);
#[cfg(target_os = "macos")]
thread_local! {static FONT:std::cell::RefCell<Renderer>=std::cell::RefCell::new(Renderer::default());}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_start(directory: *const c_char, callback: Option<Callback>) -> bool {
    // SAFETY: preserve the original bridge for reference clients.
    unsafe { rble_start_with_cache(directory, std::ptr::null(), 0, callback) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_start_with_cache(
    directory: *const c_char,
    caches: *const c_char,
    build: u32,
    callback: Option<Callback>,
) -> bool {
    if directory.is_null() {
        return false;
    }
    let Some(callback) = callback else {
        return false;
    };
    // SAFETY: Swift passes a NUL-terminated path with withCString.
    let Ok(root) = unsafe { CStr::from_ptr(directory) }.to_str() else {
        return false;
    };
    let Ok(mut slot) = APPLICATION.lock() else {
        return false;
    };
    if slot.is_some() {
        return false;
    }
    let config = Configuration::local(PathBuf::from(root));
    #[cfg(debug_assertions)]
    let config = if let Some(dir) = std::env::var_os("RBLE_LOCAL_TEST") {
        let path = PathBuf::from(dir);
        let Ok(ca) = std::fs::read(path.join("certificates/ca.pem")) else {
            return false;
        };
        Configuration {
            directory: path.join(if cfg!(target_os = "ios") {
                "client-ios"
            } else {
                "client-macos"
            }),
            loopback_ca: Some(ca),
        }
    } else {
        config
    };
    let media = if caches.is_null() {
        None
    } else {
        // SAFETY: Swift retains both NUL-terminated paths through this call.
        let Ok(path) = unsafe { CStr::from_ptr(caches) }.to_str() else {
            return false;
        };
        Some(PathBuf::from(path))
    };
    let Ok(desktop) = Desktop::start_with_cache(config, media, build, move |event| {
        if let Ok(json) = serde_json::to_vec(&event) {
            let bytes = Zeroizing::new(json);
            callback(bytes.as_ptr(), bytes.len());
        }
    }) else {
        return false;
    };
    *slot = Some(desktop);
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_send(bytes: *const u8, len: usize) -> bool {
    if bytes.is_null() || !(1..=super::MAX_COMMAND).contains(&len) {
        return false;
    }
    // SAFETY: the Swift Data.withUnsafeBytes closure owns the buffer.
    let Some(command) = super::decode_command(unsafe { slice::from_raw_parts(bytes, len) }) else {
        return false;
    };
    APPLICATION.lock().is_ok_and(|slot| {
        slot.as_ref()
            .is_some_and(|desktop| desktop.dispatch(command))
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn rble_close() {
    if let Ok(mut slot) = APPLICATION.lock() {
        slot.take();
    }
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_emoji(
    bytes: *const u8,
    len: usize,
    side: usize,
    pixels: *mut u8,
    capacity: usize,
) -> bool {
    if bytes.is_null()
        || pixels.is_null()
        || !(1..=64).contains(&len)
        || !(8..=128).contains(&side)
        || capacity != side * side * 4
    {
        return false;
    }
    // SAFETY: the caller owns the input slice and a distinct output buffer.
    let Ok(cluster) = std::str::from_utf8(unsafe { slice::from_raw_parts(bytes, len) }) else {
        return false;
    };
    FONT.with_borrow_mut(|font| {
        let Some(data) = font.render(cluster, side) else {
            return false;
        };
        // SAFETY: capacity equals the exact validated square buffer size.
        unsafe { slice::from_raw_parts_mut(pixels, capacity) }.copy_from_slice(&data);
        true
    })
}
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn rble_discard_images() {
    FONT.with_borrow_mut(Renderer::clear);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_slices(
    input: *const i32,
    len: usize,
    unit: f32,
    width: f32,
    height: f32,
    output: *mut f32,
    capacity: usize,
) -> usize {
    use crate::slices::{INPUT, OUTPUT, plan};
    if input.is_null() || output.is_null() || len != INPUT || capacity < OUTPUT {
        return 0;
    }
    // SAFETY: Rble.h specifies non-overlapping typed buffers for this call.
    let data = unsafe { &*input.cast::<[i32; INPUT]>() };
    let mut result = [0.; OUTPUT];
    let n = plan(data, unit, width, height, &mut result);
    unsafe {
        std::ptr::copy_nonoverlapping(result.as_ptr(), output, n);
    }
    n
}
