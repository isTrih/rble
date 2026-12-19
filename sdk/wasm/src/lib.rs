//! Guest bindings for Rble ABI 1. Build a cdylib for wasm32-unknown-unknown.
//! Instances are single-use. Only the host persists state and effects.
use serde::Deserialize;
pub use serde_json::{Value, json};
use std::cell::RefCell;

#[derive(Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Hook {
    Init,
    Event,
    BeforeMessageSend,
    CheckCustomPermission,
    ResolveClientConfig,
}

#[derive(Deserialize)]
#[non_exhaustive]
pub struct Call {
    pub abi: u32,
    pub hook: Hook,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub context: Value,
}

/// Event hooks can stage at most 12 commands. The host applies the whole
/// batch and cursor atomically after it revalidates every capability.
#[cfg(target_arch = "wasm32")]
pub fn emit(command: Value) {
    #[link(wasm_import_module = "rble_v1")]
    unsafe extern "C" {
        #[link_name = "emit"]
        fn host_emit(ptr: *const u8, len: u32);
    }
    let bytes = serde_json::to_vec(&command).expect("command");
    // SAFETY: the host synchronously reads exactly this initialized slice.
    unsafe { host_emit(bytes.as_ptr(), bytes.len() as u32) }
}
#[cfg(not(target_arch = "wasm32"))]
pub fn emit(_: Value) {
    panic!("guest commands require the Rble host")
}

thread_local! {
    static INPUT: RefCell<Vec<u8>>=const {RefCell::new(Vec::new())};
}

#[doc(hidden)]
pub fn allocate(length: u32) -> u32 {
    assert!(length <= 96 * 1024);
    INPUT.with_borrow_mut(|buf| {
        buf.resize(length as usize, 0);
        buf.as_mut_ptr() as u32
    })
}
#[doc(hidden)]
pub fn dispatch(ptr: u32, len: u32, handler: fn(Call) -> Value) -> u64 {
    let call = INPUT.with_borrow(|buf| {
        assert_eq!((ptr, len), (buf.as_ptr() as u32, buf.len() as u32));
        serde_json::from_slice::<Call>(buf).expect("invalid input")
    });
    assert_eq!(call.abi, 1);
    let result = handler(call);
    if result.is_null() {
        return 0;
    }
    let bytes = serde_json::to_vec(&result).expect("invalid output");
    assert!(bytes.len() <= 32 * 1024);
    // Reuse staging memory. It stays valid until the fresh instance is dropped.
    INPUT.with_borrow_mut(|buf| {
        *buf = bytes;
        ((buf.as_ptr() as u64) << 32) | buf.len() as u64
    })
}

/// Export the two entry points once from a guest cdylib.
#[macro_export]
macro_rules! export {
    ($handler:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn rble_alloc(len: u32) -> u32 {
            $crate::allocate(len)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn rble_handle(ptr: u32, len: u32) -> u64 {
            $crate::dispatch(ptr, len, $handler)
        }
    };
}
