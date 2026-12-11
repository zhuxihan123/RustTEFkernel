//! Android entry for System.load (TEFManager and tefloader).
//! Only the game thread that successfully initializes IL2CPP may start the kernel.

mod storage;

use jni::{JavaVM, sys};
use std::{
    ffi::{CString, c_char, c_int, c_void},
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicPtr, Ordering},
    },
};

pub(crate) use storage::open;

const IL2CPP: &std::ffi::CStr = c"libil2cpp.so";
const SHADOWHOOK_MODE_MULTI: c_int = 2;
static ORIGINAL: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static STARTED: AtomicBool = AtomicBool::new(false);
static STORAGE: OnceLock<storage::Storage> = OnceLock::new();

#[link(name = "shadowhook", kind = "static")]
unsafe extern "C" {
    fn shadowhook_init(mode: c_int, debuggable: bool) -> c_int;
    fn shadowhook_hook_sym_name(
        library: *const c_char,
        symbol: *const c_char,
        replacement: *mut c_void,
        original: *mut *mut c_void,
    ) -> *mut c_void;
    fn shadowhook_get_errno() -> c_int;
    fn shadowhook_dlopen(name: *const c_char) -> *mut c_void;
    fn shadowhook_dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn shadowhook_dlclose(handle: *mut c_void);
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

pub(crate) fn log(priority: c_int, message: &str) {
    if let Ok(text) = CString::new(message) {
        // SAFETY: Both strings are NUL-terminated and borrowed only for this logcat call.
        unsafe { __android_log_write(priority, c"RustTEFkernel".as_ptr(), text.as_ptr()) };
    }
}

/// # Safety
/// Called by ART on the System.load thread with its process-lifetime JavaVM.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn JNI_OnLoad(vm: *mut sys::JavaVM, _: *mut c_void) -> sys::jint {
    // SAFETY: ART supplies its own VM. Rust never destroys or detaches the host VM.
    let vm = match unsafe { JavaVM::from_raw(vm) } {
        Ok(vm) => vm,
        Err(_) => return sys::JNI_ERR,
    };
    if let Err(error) = bootstrap(vm) {
        log(6, &format!("Kernel disabled: {error}"));
    }
    // A missing Manager or unsupported device must not prevent the game from loading.
    sys::JNI_VERSION_1_6
}

pub(crate) fn initialize_hooks() -> Result<(), String> {
    // SAFETY: The mode matches shadowhook.h. The library manages its own global state.
    let status = unsafe { shadowhook_init(SHADOWHOOK_MODE_MULTI, false) };
    if status != 0 {
        return Err(format!("shadowhook_init failed ({status})"));
    }
    Ok(())
}
fn bootstrap(vm: JavaVM) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let storage = storage::Storage::discover(vm)?;
    if STORAGE.set(storage).is_err() {
        return Ok(());
    }
    initialize_hooks()?;
    // SAFETY: All addresses live for the process. ShadowHook accepts pending libraries
    // and publishes the trampoline with a release store before activating the proxy.
    let stub = unsafe {
        shadowhook_hook_sym_name(
            IL2CPP.as_ptr(),
            c"il2cpp_init".as_ptr(),
            il2cpp_init as *mut c_void,
            ORIGINAL.as_ptr(),
        )
    };
    if stub.is_null() {
        // SAFETY: ShadowHook is initialized and reports errors on this thread.
        let error = unsafe { shadowhook_get_errno() };
        return Err(format!("Cannot observe il2cpp_init ({error})").into());
    }
    log(
        4,
        concat!(env!("CARGO_PKG_VERSION"), " waiting for il2cpp_init"),
    );
    Ok(())
}

fn game_ready() -> bool {
    // SAFETY: Called inside the game's il2cpp_init. The game keeps the library
    // loaded. Only ShadowHook's temporary lookup handle needs closing here.
    unsafe {
        let handle = shadowhook_dlopen(IL2CPP.as_ptr());
        if handle.is_null() {
            return false;
        }
        let ready = crate::il2cpp::initialize(|name| shadowhook_dlsym(handle, name.as_ptr()));
        if ready {
            crate::arrays::initialize(|name| shadowhook_dlsym(handle, name.as_ptr()));
        }
        shadowhook_dlclose(handle);
        ready
    }
}

unsafe extern "C" fn il2cpp_init(name: *const c_char) -> c_int {
    type Init = unsafe extern "C" fn(*const c_char) -> c_int;
    let address = ORIGINAL.load(Ordering::Acquire);
    if address.is_null() {
        log(6, "Missing il2cpp_init trampoline");
        return 0;
    }
    // SAFETY: The proxy matches the original C signature from il2cpp_api.h.
    // Forward the caller's borrowed name exactly once on the same thread.
    let result = unsafe { std::mem::transmute::<*mut c_void, Init>(address)(name) };
    if result != 0 && !STARTED.load(Ordering::Acquire) {
        if !game_ready() {
            log(6, "IL2CPP domain or current thread unavailable");
        } else if let Some(storage) = STORAGE.get()
            && !STARTED.swap(true, Ordering::AcqRel)
        {
            crate::il2cpp::install();
            match crate::runtime::start(&storage.root) {
                Ok(()) => log(4, "Rust runtime started"),
                Err(error) => log(6, &format!("Runtime start failed: {error}")),
            }
        }
    }
    result
}
