use super::*;
use std::sync::atomic::{AtomicI32, Ordering};

static KIND: AtomicI32 = AtomicI32::new(0x06);
static FLAGS: AtomicI32 = AtomicI32::new(0x10);
static LAST: AtomicI32 = AtomicI32::new(0);
static FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn fixture() -> std::sync::MutexGuard<'static, ()> {
    let guard = FIXTURE.lock().unwrap();
    KIND.store(0x06, Ordering::Relaxed);
    FLAGS.store(0x10, Ordering::Relaxed);
    LAST.store(0, Ordering::Relaxed);
    // SAFETY: Each fake export has the declared C ABI and static lifetime.
    unsafe {
        assert!(initialize(resolve));
    }
    guard
}

extern "C" fn root(h: Handle, pinned: bool) -> Handle {
    if pinned { null_mut() } else { h }
}
extern "C" fn unroot(_: Handle) {
    LAST.fetch_add(1, Ordering::Relaxed);
}
extern "C" fn offset(_: Handle) -> usize {
    0
}
extern "C" fn yes(_: Handle) -> bool {
    true
}
extern "C" fn no(_: Handle) -> bool {
    false
}
extern "C" fn token(_: Handle) -> u32 {
    17
}
extern "C" fn arity(_: Handle) -> u32 {
    1
}
extern "C" fn param(h: Handle, _: u32) -> Handle {
    h
}
extern "C" fn name(_: Handle) -> Name {
    c"Test".as_ptr()
}
extern "C" fn arg_name(_: Handle, _: u32) -> Name {
    c"argument".as_ptr()
}
extern "C" fn width(_: Handle, _: *mut u32) -> i32 {
    4
}
extern "C" fn set_static(_: Handle, value: Handle) {
    LAST.store(value.addr() as i32, Ordering::Relaxed);
}
extern "C" fn set_instance(instance: Handle, field: Handle, value: Handle) {
    if instance != field {
        LAST.store(value.addr() as i32 + 1, Ordering::Relaxed);
    }
}
unsafe extern "C" fn invoke(
    _: Handle,
    _: Handle,
    args: *mut Handle,
    exception: *mut Handle,
) -> Handle {
    // SAFETY: Fake method takes exactly one i32, and the runtime wrapper
    // supplies writable exception storage. The test keeps its slot alive.
    unsafe {
        let arg = args.read();
        if arg.cast::<i32>().read() < 0 {
            exception.write(handle());
        }
        arg
    }
}

extern "C" fn handle() -> Handle {
    std::ptr::dangling_mut::<u8>().cast()
}

extern "C" fn identity(h: Handle) -> Handle {
    h
}

unsafe extern "C" fn assemblies(_: Handle, count: *mut usize) -> *const Handle {
    // SAFETY: Test supplies a writable usize and a static, immutable pointer
    // array valid for every call. No test handle is ever dereferenced.
    static ASSEMBLIES: [usize; 2] = [0, 1];
    unsafe { count.write(ASSEMBLIES.len()) };
    ASSEMBLIES.as_ptr().cast()
}

unsafe extern "C" fn class(_: Handle, namespace: Name, name: Name) -> Handle {
    // SAFETY: Tests pass NUL-terminated literals or a live CString.
    unsafe {
        if CStr::from_ptr(namespace) == c"Terraria.ID" && CStr::from_ptr(name) == c"ItemID" {
            return handle();
        }
    }
    null_mut()
}

unsafe extern "C" fn lookup_field(_: Handle, name: Name) -> Handle {
    // SAFETY: Test passes the static Count name.
    if unsafe { CStr::from_ptr(name) } == c"Count" {
        handle()
    } else {
        null_mut()
    }
}

extern "C" fn field_flags(_: Handle) -> c_int {
    FLAGS.load(Ordering::Relaxed)
}

extern "C" fn kind(_: Handle) -> c_int {
    KIND.load(Ordering::Relaxed)
}

extern "C" fn class_init(_: Handle) {}

unsafe extern "C" fn read(_: Handle, out: Handle) {
    // SAFETY: Both Count and patchlib_field_get_value supply aligned storage
    // of at least the declared field width.
    unsafe {
        match kind(handle()) {
            0x06 | 0x07 => out.cast::<u16>().write(50_000),
            0x08 => out.cast::<i32>().write(80_000),
            _ => {}
        }
    }
}

static TEXT: [u16; 3] = [0x6cf0, 0xd83c, 0xdf31];
extern "C" fn chars(_: Handle) -> *const u16 {
    TEXT.as_ptr()
}
extern "C" fn len(_: Handle) -> i32 {
    TEXT.len() as i32
}

fn resolve(name: &CStr) -> Handle {
    match name.to_bytes() {
        b"il2cpp_domain_get" | b"il2cpp_thread_current" => handle as Handle,
        b"il2cpp_domain_get_assemblies" => assemblies as Handle,
        b"il2cpp_assembly_get_image" | b"il2cpp_field_get_type" => identity as Handle,
        b"il2cpp_class_from_name" => class as Handle,
        b"il2cpp_class_get_field_from_name" => lookup_field as Handle,
        b"il2cpp_field_get_flags" => field_flags as Handle,
        b"il2cpp_type_get_type" => kind as Handle,
        b"il2cpp_runtime_class_init" => class_init as Handle,
        b"il2cpp_field_static_get_value" => read as Handle,
        b"il2cpp_string_chars" => chars as Handle,
        b"il2cpp_string_length" => len as Handle,
        b"il2cpp_gchandle_new" => root as Handle,
        b"il2cpp_gchandle_free" => unroot as Handle,
        b"il2cpp_field_set_value" => set_instance as Handle,
        b"il2cpp_field_static_set_value" => set_static as Handle,
        b"il2cpp_field_get_offset" => offset as Handle,
        b"il2cpp_class_is_valuetype" | b"il2cpp_method_is_instance" => yes as Handle,
        b"il2cpp_type_is_byref" | b"il2cpp_class_is_enum" => no as Handle,
        b"il2cpp_method_get_token" => token as Handle,
        b"il2cpp_method_get_param_count" => arity as Handle,
        b"il2cpp_method_get_param" => param as Handle,
        b"il2cpp_method_get_param_name" => arg_name as Handle,
        b"il2cpp_class_get_name" | b"il2cpp_class_get_namespace" => self::name as Handle,
        b"il2cpp_class_from_type"
        | b"il2cpp_method_get_return_type"
        | b"il2cpp_object_unbox"
        | b"il2cpp_method_get_class"
        | b"il2cpp_object_new" => identity as Handle,
        b"il2cpp_class_value_size" => width as Handle,
        b"il2cpp_runtime_invoke" => invoke as Handle,
        _ => null_mut(),
    }
}

#[test]
fn only_resolved_abis_are_bound_and_count_respects_metadata() {
    let _guard = fixture();
    // SAFETY: Test function addresses match the declared runtime ABI and
    // remain valid until process exit. No game library is loaded here.
    unsafe {
        assert!(!initialize(|_| null_mut()));
        assert!(initialize(resolve));
        assert!(symbol(b"patchlib_type_get_type").is_some());
        assert!(symbol(b"patchlib_type_get_field").is_some());
        assert!(symbol(b"patchlib_thread_attach").is_none());
        assert!(symbol(b"patchlib_field_get_value").is_none());
        assert!(symbol(b"patchlib_string_create").is_none());
        assert_eq!(vanilla_count("UnknownID"), None);
        assert_eq!(vanilla_count("ItemID"), None); // signed 16-bit, negative
        KIND.store(0x07, Ordering::Relaxed);
        assert_eq!(vanilla_count("ItemID"), Some(50_000));
        KIND.store(0x08, Ordering::Relaxed);
        assert_eq!(vanilla_count("ItemID"), Some(80_000));
        FLAGS.store(0, Ordering::Relaxed);
        assert_eq!(vanilla_count("ItemID"), None);
        FLAGS.store(0x10, Ordering::Relaxed);
        KIND.store(0x11, Ordering::Relaxed);
        assert_eq!(vanilla_count("ItemID"), None);
        let convert = symbol(b"patchlib_string_cstr").unwrap();
        let convert = std::mem::transmute::<
            *const c_void,
            unsafe extern "C" fn(Handle) -> *mut c_char,
        >(convert);
        assert!(convert(null_mut()).is_null());
        let s = convert(handle());
        assert!(!s.is_null());
        assert_eq!(CStr::from_ptr(s).to_str().unwrap(), "泰🌱");
        libc::free(s.cast());
    }
}

#[test]
fn root_pair_and_reference_field_assignment() {
    use super::{field::*, method::*};
    let _guard = fixture();
    KIND.store(0x0e, Ordering::Relaxed);
    let mut object = handle();
    let slot = std::ptr::from_mut(&mut object).cast();
    // SAFETY: The fixture lends pointer-valued storage and a single GC token.
    unsafe {
        assert!(symbol(b"patchlib_object_root").is_some());
        assert!(symbol(b"patchlib_field_set_value").is_some());
        let token = patchlib_object_root(object);
        assert_eq!(token, object);
        patchlib_object_unroot(token);
        patchlib_object_unroot(null_mut());
        assert_eq!(LAST.load(Ordering::Relaxed), 1);
        LAST.store(0, Ordering::Relaxed);
        assert_eq!(patchlib_field_get_type(handle()), 13);
        patchlib_field_set_value(handle(), null_mut(), slot);
        assert_eq!(LAST.load(Ordering::Relaxed), 1);
        FLAGS.store(0, Ordering::Relaxed);
        patchlib_field_set_value(handle(), slot, slot);
        assert_eq!(LAST.load(Ordering::Relaxed), 2);
        FLAGS.store(0x50, Ordering::Relaxed);
        patchlib_field_set_value(handle(), null_mut(), slot);
        assert_eq!(LAST.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn method_signature_invocation_and_exception() {
    use super::method::*;
    let _guard = fixture();
    KIND.store(0x08, Ordering::Relaxed);
    let mut signature = Signature::default();
    #[cfg(target_pointer_width = "64")]
    assert_eq!(size_of::<Signature>(), 128);
    let mut arg = 42i32;
    let argv = [std::ptr::from_mut(&mut arg).cast()];
    let mut output = 0i32;
    let out = std::ptr::from_mut(&mut output).cast();
    // SAFETY: All handles are test-only. The method takes and returns one
    // i32. Signature buffers are freed before releasing the fixture lock.
    unsafe {
        assert!(symbol(b"patchlib_method_get_signature").is_some());
        assert!(symbol(b"patchlib_method_invoke_args").is_some());
        assert!(symbol(b"patchlib_method_get_pointer").is_some());
        let mut entry = handle();
        assert_eq!(
            collections::patchlib_method_get_pointer(std::ptr::from_mut(&mut entry).cast()),
            handle()
        );
        assert!(collections::patchlib_method_get_pointer(null_mut()).is_null());
        assert_eq!(patchlib_method_get_param_count(null_mut()), -1);
        assert_eq!(patchlib_method_get_return_type(handle()), 3);
        assert_eq!(patchlib_method_get_token(handle()), 17);
        assert!(patchlib_method_get_signature(handle(), &mut signature));
        assert!(patchlib_method_signature_free(&mut signature));
        assert!(!patchlib_method_invoke_args(
            handle(),
            null_mut(),
            out,
            argv.as_ptr()
        ));
        assert!(patchlib_method_invoke_args(
            handle(),
            handle(),
            out,
            argv.as_ptr()
        ));
        assert_eq!(output, 42);
        KIND.store(0x15, Ordering::Relaxed);
        assert!(!patchlib_method_invoke_args(
            handle(),
            handle(),
            out,
            argv.as_ptr()
        ));
        KIND.store(0x08, Ordering::Relaxed);
        let mut object = null_mut();
        assert!(patchlib_constructor_invoke(
            handle(),
            &mut object,
            argv.as_ptr()
        ));
        assert_eq!(object, handle());
        arg = -1;
        let negative = [std::ptr::from_mut(&mut arg).cast()];
        assert!(!patchlib_method_invoke_args(
            handle(),
            handle(),
            out,
            negative.as_ptr()
        ));
        assert_eq!(output, 42);
    }
}
