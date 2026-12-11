//! Android ARM64. One stable libffi closure per subscribed method. A
//! callback can unsubscribe itself. Deactivation never frees a live frame.
use super::{collections::patchlib_method_get_pointer, method::Signature, *};
use std::mem::MaybeUninit;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicPtr, Ordering},
};

type Prefix = unsafe extern "C" fn(Handle, *mut Handle, *const Signature, Handle) -> bool;
type Postfix = unsafe extern "C" fn(Handle, *mut Handle, Handle, *const Signature);
#[link(name = "ffi", kind = "static")]
unsafe extern "C" {
    static ffi_type_void: u8;
    static ffi_type_pointer: u8;
    static ffi_type_sint8: u8;
    static ffi_type_uint8: u8;
    static ffi_type_sint16: u8;
    static ffi_type_uint16: u8;
    static ffi_type_sint32: u8;
    static ffi_type_uint32: u8;
    static ffi_type_sint64: u8;
    static ffi_type_uint64: u8;
    static ffi_type_float: u8;
    static ffi_type_double: u8;
    fn ffi_prep_cif(cif: Handle, abi: u32, n: u32, ret: Handle, args: *mut Handle) -> i32;
    fn ffi_prep_closure_loc(
        mem: Handle,
        cif: Handle,
        cb: unsafe extern "C" fn(Handle, Handle, *mut Handle, Handle),
        ctx: Handle,
        code: Handle,
    ) -> i32;
    fn ffi_call(cif: Handle, f: Handle, ret: Handle, args: *mut Handle);
    fn shadowhook_hook_func_addr(target: Handle, detour: Handle, original: *mut Handle) -> Handle;
    fn shadowhook_unhook(stub: Handle) -> i32;
}
fn kind(k: i32) -> Option<Handle> {
    let ptr = match k {
        0 => &raw const ffi_type_void,
        1 => &raw const ffi_type_sint8,
        2 => &raw const ffi_type_sint16,
        3 => &raw const ffi_type_sint32,
        4 => &raw const ffi_type_sint64,
        5 | 9 => &raw const ffi_type_uint8,
        6 | 14 => &raw const ffi_type_uint16,
        7 => &raw const ffi_type_uint32,
        8 => &raw const ffi_type_uint64,
        10 => &raw const ffi_type_float,
        11 => &raw const ffi_type_double,
        12 | 13 => &raw const ffi_type_pointer,
        _ => return None, // A value struct needs its exact aggregate ABI.
    };
    Some(ptr.cast_mut().cast())
}

// Pinned ARM64 libffi uses an inline trampoline. Its default Android
// allocator returns a non-executable heap pointer. Never change heap pages.
const CLOSURE_BYTES: usize = 256;
struct Entry {
    sig: Signature,
    pre: Option<Prefix>,
    post: Option<Postfix>,
    enabled: AtomicBool,
    original: AtomicPtr<c_void>,
    types: Vec<Handle>,
    cif: [MaybeUninit<u128>; 8],
    closure: Handle,
}
// SAFETY: After publication only the enabled flag and the trampoline are
// mutable. Metadata and libffi types have process lifetime. Component callbacks
// are disabled before dropping the library during single-threaded rollback.
unsafe impl Send for Entry {}
unsafe impl Sync for Entry {}
impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: Only failed installs drop the entry before publication.
        unsafe {
            if !self.closure.is_null() {
                libc::munmap(self.closure, CLOSURE_BYTES);
            }
            method::patchlib_method_signature_free(&mut self.sig);
        }
    }
}

static SUBS: Mutex<Vec<&'static Entry>> = Mutex::new(Vec::new());
struct Typed {
    method: usize,
    stub: usize,
    callback: usize,
}
static TYPED: Mutex<Vec<Typed>> = Mutex::new(Vec::new());

// LuaLoader 4.0 build 61 can leave a subscription after cleanup_ml. Match
// the callback address, not the game method (several owners can hook it).
pub(crate) fn detach_hooks(belongs: impl Fn(usize) -> bool) -> bool {
    let Ok(entries) = SUBS.lock() else {
        return false;
    };
    for entry in entries.iter() {
        if entry.enabled.load(Ordering::Acquire)
            && (entry.pre.is_some_and(|f| belongs(f as usize))
                || entry.post.is_some_and(|f| belongs(f as usize)))
        {
            entry.enabled.store(false, Ordering::Release);
        }
    }
    drop(entries);
    let Ok(mut typed) = TYPED.lock() else {
        return false;
    };
    let mut ok = true;
    typed.retain(|entry| {
        if !belongs(entry.callback) {
            return true;
        }
        // SAFETY: This is a live stub from our own ShadowHook instance.
        let failed = unsafe { shadowhook_unhook(entry.stub as Handle) } != 0;
        ok &= !failed;
        failed
    });
    ok
}

#[cfg(test)]
pub(crate) fn active_hooks() -> (usize, usize) {
    let subscribed = SUBS
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.enabled.load(Ordering::Acquire))
        .count();
    (subscribed, TYPED.lock().unwrap().len())
}

unsafe extern "C" fn dispatch(cif: Handle, ret: Handle, args: *mut Handle, ctx: Handle) {
    // SAFETY: libffi supplies the argument slots described by this closure's
    // pinned CIF. Only instance methods include a leading receiver slot.
    unsafe {
        let e = &*ctx.cast::<Entry>();
        let (obj, params) = if e.sig.is_instance {
            ((*args).cast::<Handle>().read(), args.add(1))
        } else {
            (null_mut(), args)
        };
        let skip = e.enabled.load(Ordering::Acquire)
            && e.pre.is_some_and(|pre| pre(obj, params, &e.sig, ret));
        if !skip {
            ffi_call(cif, e.original.load(Ordering::Acquire), ret, args);
        }
        if e.enabled.load(Ordering::Acquire)
            && let Some(post) = e.post
        {
            post(obj, params, ret, &e.sig)
        }
    }
}
pub(super) unsafe extern "C" fn typed(m: Handle, f: Handle, orig: *mut Handle) -> bool {
    if m.is_null() || f.is_null() || orig.is_null() {
        return false;
    }
    let Ok(mut map) = TYPED.lock() else {
        return false;
    };
    if map.iter().any(|v| v.method == m as usize) {
        return false;
    }
    // SAFETY: Caller lends exact method ABI detour and aligned writable
    // trampoline storage until the paired uninstall.
    unsafe {
        let target = patchlib_method_get_pointer(m);
        if target.is_null() {
            return false;
        }
        let stub = shadowhook_hook_func_addr(target, f, orig);
        if stub.is_null() {
            return false;
        }
        map.push(Typed {
            method: m as usize,
            stub: stub as usize,
            callback: f as usize,
        });
        true
    }
}
extern "C" fn untyped(m: Handle) -> bool {
    let Ok(mut map) = TYPED.lock() else {
        return false;
    };
    let Some(i) = map.iter().position(|v| v.method == m as usize) else {
        return false;
    };
    // SAFETY: The tracked stub came from this instance of ShadowHook.
    if unsafe { shadowhook_unhook(map[i].stub as Handle) } != 0 {
        return false;
    }
    map.swap_remove(i);
    true
}

pub(super) unsafe extern "C" fn subscribe(
    m: Handle,
    pre: Option<Prefix>,
    post: Option<Postfix>,
) -> i16 {
    if m.is_null() || pre.is_none() && post.is_none() {
        return -1;
    }
    let Ok(mut entries) = SUBS.lock() else {
        return -1;
    };
    if entries.len() >= i16::MAX as usize {
        return -1;
    }
    let mut e = Box::new(Entry {
        sig: Signature::default(),
        pre,
        post,
        enabled: AtomicBool::new(true),
        original: AtomicPtr::new(null_mut()),
        types: Vec::new(),
        cif: [MaybeUninit::uninit(); 8],
        closure: null_mut(),
    });
    // SAFETY: SDK metadata and the pinned callback owners outlive all calls.
    // AArch64 FFI_SYSV=1. Storage is aligned and larger than ffi_cif and
    // ffi_closure in the pinned Android build. No aggregate ABI guessing.
    unsafe {
        let target = patchlib_method_get_pointer(m);
        if target.is_null() || !method::patchlib_method_get_signature(m, &mut e.sig) {
            return -1;
        }
        let Some(result) = kind(e.sig.return_type) else {
            return -1;
        };
        if e.sig.is_instance {
            e.types.push(kind(12).unwrap())
        }
        for i in 0..e.sig.arg_types.size {
            let Some(t) = kind(*e.sig.arg_types.data.cast::<i32>().add(i)) else {
                return -1;
            };
            e.types.push(t)
        }
        if let Some(generic) = API.get().and_then(|api| api.method_is_generic)
            && generic(m)
        {
            e.types.push(kind(12).unwrap())
        }
        let cif = e.cif.as_mut_ptr().cast();
        if ffi_prep_cif(cif, 1, e.types.len() as u32, result, e.types.as_mut_ptr()) != 0 {
            return -1;
        }
        // mmap rounds this exclusive mapping to the device page size.
        // Permit writes only while constructing the closure. Publish only RX code.
        let code = libc::mmap(
            null_mut(),
            CLOSURE_BYTES,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if code == libc::MAP_FAILED {
            return -1;
        }
        e.closure = code;
        if ffi_prep_closure_loc(e.closure, cif, dispatch, (&raw mut *e).cast(), code) != 0
            || libc::mprotect(code, CLOSURE_BYTES, libc::PROT_READ | libc::PROT_EXEC) != 0
        {
            return -1;
        }
        let stub = shadowhook_hook_func_addr(target, code, e.original.as_ptr());
        if stub.is_null() {
            return -1;
        }
        entries.push(Box::leak(e));
        entries.len() as i16
    }
}
extern "C" fn unsubscribe(id: i16) -> bool {
    if id <= 0 {
        return false;
    }
    SUBS.lock()
        .ok()
        .and_then(|s| s.get(id as usize - 1).copied())
        .is_some_and(|e| e.enabled.swap(false, Ordering::AcqRel))
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    Some(match name {
        b"patchlib_install_prepost_hook" => subscribe as *const c_void,
        b"patchlib_uninstall_hook" => unsubscribe as *const c_void,
        b"patchlib_install_typed_hook" => typed as *const c_void,
        b"patchlib_uninstall_typed_hook" => untyped as *const c_void,
        _ => return None,
    })
}
