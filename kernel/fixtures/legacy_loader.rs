//! Independent Android Loader built by rustc. Layouts follow modloader_core.h,
//! vector.h and tefpkg.h from TEF-Project 923fe11b. No kernel imports at link time.
#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

type Text = *const c_char;
type ModCallback = extern "C" fn(Option<&Manifest>) -> c_int;
type LoaderCallback = extern "C" fn(Option<&LoaderEntry>) -> c_int;

#[repr(C)]
struct Manifest {
    path: Text,
    mod_id: Text,
    private_dir: Text,
    logs_dir: Text,
}

#[repr(C)]
struct LoaderInfo {
    pkg_id: Text,
    version_code: c_int,
    version: Text,
    api_version: c_int,
    dependency_count: c_int,
    dependencies: *const Text,
}

// SAFETY: The only LoaderInfo is immutable, with static strings and no dependencies.
unsafe impl Sync for LoaderInfo {}

#[repr(C)]
struct LoaderOps {
    load_mod: ModCallback,
    unload_mod: Option<ModCallback>,
    reload_mod: Option<ModCallback>,
    init_mod: ModCallback,
    multiplayer_info: Option<extern "C" fn(*const Manifest) -> *const c_void>,
    init_ml: LoaderCallback,
    cleanup_ml: LoaderCallback,
    get_info: extern "C" fn() -> *const LoaderInfo,
}

#[repr(C)]
struct LoaderEntry {
    info: *const LoaderInfo,
    ops: *const LoaderOps,
    package: *const c_void,
    private_dir: Text,
    logs_dir: Text,
}

#[repr(C)]
#[derive(Default)]
struct Vector {
    data: *mut c_void,
    size: usize,
    capacity: usize,
    elem_size: usize,
}

#[repr(C, packed)]
struct PackageEntry {
    index: u32,
    offset: u32,
    stored_size: u32,
    original_size: u32,
    checksum: u64,
    timestamp: u64,
    codec: u8,
    level: u8,
}

// These exported, writable pointers must be populated before ml_create.
#[unsafe(no_mangle)]
static mut tefstd_vector_init: Option<unsafe extern "C" fn(*mut Vector, usize) -> bool> = None;
#[unsafe(no_mangle)]
static mut tefstd_vector_destroy: Option<unsafe extern "C" fn(*mut Vector)> = None;
#[unsafe(no_mangle)]
static mut tefpkg_get_entry_info: Option<
    unsafe extern "C" fn(*const c_void, u32, *mut *const PackageEntry) -> c_int,
> = None;
#[unsafe(no_mangle)]
static mut tefpkg_verify_pkg: Option<unsafe extern "C" fn(*const c_void) -> c_int> = None;
#[unsafe(no_mangle)]
static mut tefpkg_verify_entry: Option<unsafe extern "C" fn(*const c_void, u32) -> c_int> = None;
#[unsafe(no_mangle)]
static mut tefpkg_verify_signature: Option<unsafe extern "C" fn(*const c_void, u64) -> c_int> =
    None;

static TRACE: Mutex<Option<File>> = Mutex::new(None);
static INFO: LoaderInfo = LoaderInfo {
    pkg_id: c"test.lua".as_ptr(),
    version_code: 1,
    version: c"1.0".as_ptr(),
    api_version: 1,
    dependency_count: 0,
    dependencies: ptr::null(),
};

extern "C" fn get_info() -> *const LoaderInfo {
    &INFO
}

fn check_sdk(entry: &LoaderEntry) -> Option<()> {
    if !ptr::eq(entry.info, &INFO) || entry.ops != ml_create() || entry.package.is_null() {
        return None;
    }
    let mut vec = Vector::default();
    let mut first = ptr::null();
    // SAFETY: One game thread invokes callbacks after binding, with live SDK
    // pointers and a borrowed package through cleanup. The SDK writes only into
    // the supplied local slots and destroys the vector it initialized.
    unsafe {
        let destroy = tefstd_vector_destroy?;
        if !tefstd_vector_init?(&mut vec, 7) {
            return None;
        }
        let initialized = vec.elem_size == 7 && vec.size == 0;
        destroy(&mut vec);
        if !initialized || tefpkg_get_entry_info?(entry.package, 1, &mut first) != 0 {
            return None;
        }
        let item = first.as_ref()?;
        let fingerprint = u64::from_le_bytes(*b"test.lua");
        (item.index == 1
            && item.original_size > 0
            && tefpkg_verify_pkg?(entry.package) == 0
            && tefpkg_verify_signature?(entry.package, fingerprint) == 0
            && tefpkg_verify_entry?(entry.package, 1) == 0)
            .then_some(())
    }
}

fn loader_event(entry: Option<&LoaderEntry>, cleanup: bool) -> Option<()> {
    let entry = entry?;
    check_sdk(entry)?;
    let mut trace = TRACE.lock().ok()?;
    if cleanup {
        return writeln!(trace.take()?, "cleanup_ml").ok();
    }
    if trace.is_none() {
        if entry.logs_dir.is_null() {
            return None;
        }
        // SAFETY: The SDK lends this C path until cleanup. No reference escapes.
        let logs = unsafe { CStr::from_ptr(entry.logs_dir) }.to_str().ok()?;
        let dir = Path::new(logs);
        fs::create_dir_all(dir).ok()?;
        *trace = Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("events.txt"))
                .ok()?,
        );
    }
    writeln!(trace.as_mut()?, "init_ml").ok()
}

fn mod_event(event: &str, manifest: Option<&Manifest>) -> Option<()> {
    let id = manifest?.mod_id;
    if id.is_null() {
        return None;
    }
    // SAFETY: A live SDK manifest owns the NUL-terminated ID for this callback.
    let id = unsafe { CStr::from_ptr(id) }.to_str().ok()?;
    writeln!(TRACE.lock().ok()?.as_mut()?, "{event} {id}").ok()
}

extern "C" fn init_ml(entry: Option<&LoaderEntry>) -> c_int {
    loader_event(entry, false).map_or(-1, |_| 0)
}

extern "C" fn cleanup_ml(entry: Option<&LoaderEntry>) -> c_int {
    loader_event(entry, true).map_or(-1, |_| 0)
}

extern "C" fn load_mod(manifest: Option<&Manifest>) -> c_int {
    mod_event("load_mod", manifest).map_or(-1, |_| 0)
}

extern "C" fn init_mod(manifest: Option<&Manifest>) -> c_int {
    mod_event("init_mod", manifest).map_or(-1, |_| 0)
}

#[unsafe(no_mangle)]
extern "C" fn ml_create() -> *const LoaderOps {
    static OPS: LoaderOps = LoaderOps {
        load_mod,
        unload_mod: None,
        reload_mod: None,
        init_mod,
        multiplayer_info: None,
        init_ml,
        cleanup_ml,
        get_info,
    };
    &OPS
}
