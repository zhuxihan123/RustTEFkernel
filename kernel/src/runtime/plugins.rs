//! Plugin registration is synchronous on the loading thread. The plugin owns
//! its code, the kernel owns the copied names, and consumers unload first.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_int, c_void};

use super::Native;

#[repr(C)]
struct Info {
    id: *const c_char,
    name: *const c_char,
    author: *const c_char,
    version: *const c_char,
    version_code: c_int,
}

#[repr(C)]
struct Operations {
    initialize: Option<unsafe extern "C" fn(*mut Exports) -> bool>,
    cleanup: Option<unsafe extern "C" fn(*mut Exports)>,
    info: Option<unsafe extern "C" fn() -> *const Info>,
}

#[derive(Default)]
struct Exports {
    names: RefCell<BTreeMap<Vec<u8>, *const c_void>>,
}

unsafe extern "C" fn register(
    handle: *mut Exports,
    name: *const c_char,
    address: *const c_void,
) -> bool {
    if handle.is_null() || name.is_null() || address.is_null() {
        return false;
    }
    // SAFETY: The initializing plugin supplies its opaque handle and a
    // borrowed C string. It keeps the address live until cleanup.
    let (exports, name) = unsafe { (&*handle, CStr::from_ptr(name).to_bytes()) };
    if name.is_empty() || crate::binding::kernel_symbol(name).is_some() {
        return false;
    }
    let Ok(mut table) = exports.names.try_borrow_mut() else {
        return false;
    };
    table.insert(name.to_vec(), address);
    true
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    match name {
        b"tpf_register_symbol" => Some(register as *const c_void),
        _ => None,
    }
}

pub(super) struct Plugin {
    exports: Box<Exports>,
    cleanup: Option<unsafe extern "C" fn(*mut Exports)>,
    _native: Native,
}

impl Plugin {
    pub(super) fn open(native: Native, id: &str) -> Result<Self, String> {
        // SAFETY: Native validated the expected entry, whose static table
        // is borrowed until _native drops, after the cleanup call.
        let ops = unsafe { native.create::<Operations>()?.as_ref() }.ok_or("null plugin table")?;
        let info = ops.info.ok_or("missing plugin.get_info")?;
        let init = ops.initialize.ok_or("missing plugin.initialize")?;
        // SAFETY: The plugin keeps its metadata alive for the session.
        unsafe {
            let info = info().as_ref().ok_or("null plugin info")?;
            if info.id.is_null() || CStr::from_ptr(info.id).to_bytes() != id.as_bytes() {
                return Err(format!("plugin ID mismatch for {id}"));
            }
        }
        let mut exports = Box::<Exports>::default();
        // SAFETY: Stable opaque handle. Registration must finish before
        // returning success. Initialize failure transfers no ownership.
        if !unsafe { init(&raw mut *exports) } {
            return Err(format!("plugin {id} failed"));
        }
        Ok(Self {
            exports,
            cleanup: ops.cleanup,
            _native: native,
        })
    }

    pub(super) fn lookup(&self, name: &[u8]) -> Option<*const c_void> {
        self.exports.names.borrow().get(name).copied()
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup {
            // SAFETY: Same handle as initialize. No consumers remain.
            unsafe { cleanup(&raw mut *self.exports) };
        }
    }
}
