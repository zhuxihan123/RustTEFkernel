//! SDK array callbacks run on a thread attached to IL2CPP. Callers root the
//! array through the call and provide one full native element per value pointer.
//! Data starts at Unity's exported header size, independent of field layout.

use std::ffi::{CStr, c_int, c_void};
use std::ptr::{self, null_mut};
use std::sync::OnceLock;

type Handle = *mut c_void;
type Alloc = unsafe extern "C" fn(Handle, usize) -> Handle;
type Query = unsafe extern "C" fn(Handle) -> Handle;
type Predicate = unsafe extern "C" fn(Handle) -> bool;
type Barrier = unsafe extern "C" fn(Handle, *mut Handle, Handle);
type IntQuery = unsafe extern "C" fn(Handle) -> c_int;

struct Api {
    header: Option<usize>,
    length: Option<unsafe extern "C" fn(Handle) -> u32>,
    class: Option<Query>,
    element: Option<Query>,
    size: Option<IntQuery>,
    rank: Option<IntQuery>,
    is_value: Option<Predicate>,
    has_refs: Option<Predicate>,
    barrier: Option<Barrier>,
    new: Option<Alloc>,
    specific: Option<Alloc>,
}

static API: OnceLock<Api> = OnceLock::new();

/// SAFETY: lookup resolves the process-lifetime exports declared by Unity's
/// il2cpp-api-functions.h. Only the startup thread loads this table.
pub(crate) unsafe fn initialize(mut lookup: impl FnMut(&CStr) -> Handle) {
    macro_rules! get {
        ($name:expr, $ty:ty) => {{
            let ptr = lookup($name);
            // SAFETY: Each name below is paired with its C prototype.
            (!ptr.is_null()).then(|| unsafe { std::mem::transmute::<Handle, $ty>(ptr) })
        }};
    }
    let header = get!(
        c"il2cpp_array_object_header_size",
        unsafe extern "C" fn() -> u32
    )
    // SAFETY: Initialization occurs only after il2cpp_init.
    .map(|size| unsafe { size() } as usize)
    .filter(|n| *n != 0 && n.is_multiple_of(align_of::<Handle>()));
    let _ = API.set(Api {
        header,
        length: get!(c"il2cpp_array_length", unsafe extern "C" fn(Handle) -> u32),
        class: get!(c"il2cpp_object_get_class", Query),
        element: get!(c"il2cpp_class_get_element_class", Query),
        size: get!(c"il2cpp_array_element_size", IntQuery),
        rank: get!(c"il2cpp_class_get_rank", IntQuery),
        is_value: get!(c"il2cpp_class_is_valuetype", Predicate),
        has_refs: get!(c"il2cpp_class_has_references", Predicate),
        barrier: get!(c"il2cpp_gc_wbarrier_set_field", Barrier),
        new: get!(c"il2cpp_array_new", Alloc),
        specific: get!(c"il2cpp_array_new_specific", Alloc),
    });
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    let api = API.get()?;
    match name {
        b"patchlib_array_create" => {
            api.new?;
            return Some(patchlib_array_create as *const c_void);
        }
        b"patchlib_array_element_is_reference" => {
            api.class?;
            api.element?;
            api.is_value?;
            return Some(patchlib_array_element_is_reference as *const c_void);
        }
        _ => {}
    }
    api.length?;
    match name {
        b"patchlib_array_length" => return Some(patchlib_array_length as *const c_void),
        b"patchlib_array_empty" => return Some(patchlib_array_empty as *const c_void),
        _ => {}
    }
    api.class?;
    api.size?;
    if name == b"patchlib_array_element_size" {
        return Some(patchlib_array_element_size as *const c_void);
    }
    api.header?;
    if name == b"patchlib_array_at" {
        return Some(patchlib_array_at as *const c_void);
    }
    if name == b"patchlib_array_copy_to_c" {
        return Some(patchlib_array_copy_to_c as *const c_void);
    }
    api.element?;
    api.is_value?;
    api.has_refs?;
    api.barrier?;
    Some(match name {
        b"patchlib_array_set" => patchlib_array_set as *const c_void,
        b"patchlib_array_copy" => patchlib_array_copy as *const c_void,
        b"patchlib_array_copy_from_c" => patchlib_array_copy_from_c as *const c_void,
        b"patchlib_array_fill" => patchlib_array_fill as *const c_void,
        b"patchlib_array_resize" => {
            api.rank?;
            api.specific?;
            patchlib_array_resize as *const c_void
        }
        _ => return None,
    })
}

struct Array {
    object: Handle,
    class: Handle,
    length: usize,
    width: usize,
    data: *mut u8,
}

impl Array {
    unsafe fn view(object: Handle) -> Option<Self> {
        let api = API.get()?;
        if object.is_null() {
            return None;
        }
        // SAFETY: The caller borrows a rooted IL2CPP array. The class and
        // contiguous element storage are owned by the same runtime.
        unsafe {
            let class = api.class?(object);
            if class.is_null() {
                return None;
            }
            let length = api.length?(object) as usize;
            let width = usize::try_from(api.size?(class)).ok()?;
            if !(1..=1024 * 1024).contains(&width) {
                return None;
            }
            let header = api.header?;
            if length.checked_mul(width)?.checked_add(header)? > isize::MAX as usize {
                return None;
            }
            Some(Self {
                object,
                class,
                length,
                width,
                data: object.cast::<u8>().add(header),
            })
        }
    }

    // Only callers with a live Array may request a write strategy. Value
    // structs containing managed references need per-field barriers.
    fn writer(&self) -> Option<Option<Barrier>> {
        let api = API.get()?;
        // SAFETY: Both metadata handles come from this borrowed array's class.
        unsafe {
            let element = api.element?(self.class);
            if element.is_null() {
                return None;
            }
            if api.is_value?(element) {
                return (!api.has_refs?(element)).then_some(None);
            }
            (self.width == size_of::<Handle>()).then_some(Some(api.barrier?))
        }
    }

    unsafe fn store(&self, index: usize, src: Handle, barrier: Option<Barrier>) {
        // SAFETY: The caller bounds-checks index and supplies one complete
        // element. Reference slots are aligned and updated by the runtime.
        unsafe {
            let dst = self.data.add(index * self.width);
            if let Some(write) = barrier {
                write(
                    self.object,
                    dst.cast(),
                    src.cast::<Handle>().read_unaligned(),
                );
            } else {
                ptr::copy(src.cast(), dst, self.width);
            }
        }
    }
}

pub(crate) unsafe extern "C" fn patchlib_array_create(n: usize, element: Handle) -> Handle {
    let Some(new) = API.get().and_then(|a| a.new) else {
        return null_mut();
    };
    if element.is_null() || n == 0 || n > i32::MAX as usize {
        return null_mut();
    }
    // SAFETY: The SDK passes the managed element class. Unity owns the new array.
    unsafe { new(element, n) }
}

pub(crate) unsafe extern "C" fn patchlib_array_length(array: Handle) -> usize {
    if array.is_null() {
        return 0;
    }
    // SAFETY: The SDK lends a live array on the attached callback thread.
    API.get()
        .and_then(|a| a.length)
        .map_or(0, |length| unsafe { length(array) as usize })
}

unsafe extern "C" fn patchlib_array_empty(array: Handle) -> bool {
    // SAFETY: Same input contract as the length query. Null counts as empty.
    unsafe { patchlib_array_length(array) == 0 }
}

pub(crate) unsafe extern "C" fn patchlib_array_element_size(array: Handle) -> usize {
    let Some(api) = API.get() else { return 0 };
    let (Some(class), Some(size)) = (api.class, api.size) else {
        return 0;
    };
    // SAFETY: Unity owns the live array and its class. Old empty arrays report 0.
    unsafe {
        if patchlib_array_length(array) == 0 {
            return 0;
        }
        let ty = class(array);
        if ty.is_null() {
            return 0;
        }
        size(ty).max(0) as usize
    }
}

unsafe extern "C" fn patchlib_array_element_is_reference(array: Handle) -> bool {
    let Some(api) = API.get() else { return false };
    let (Some(class), Some(element), Some(is_value)) = (api.class, api.element, api.is_value)
    else {
        return false;
    };
    if array.is_null() {
        return false;
    }
    // SAFETY: Live array and associated metadata are borrowed for this query.
    unsafe {
        let ty = class(array);
        if ty.is_null() {
            return false;
        }
        let item = element(ty);
        !item.is_null() && !is_value(item)
    }
}

pub(crate) unsafe extern "C" fn patchlib_array_at(
    array: Handle,
    index: usize,
    out: Handle,
) -> bool {
    // SAFETY: Caller supplies a rooted array and an output element of its native size.
    unsafe {
        let Some(a) = Array::view(array) else {
            return false;
        };
        if index >= a.length || out.is_null() {
            return false;
        }
        ptr::copy(a.data.add(index * a.width), out.cast(), a.width);
    }
    true
}

pub(crate) unsafe extern "C" fn patchlib_array_set(
    array: Handle,
    index: usize,
    value: Handle,
) -> bool {
    // SAFETY: The SDK passes one borrowed element matching the live array.
    unsafe {
        let Some(a) = Array::view(array) else {
            return false;
        };
        if index >= a.length || value.is_null() {
            return false;
        }
        let Some(write) = a.writer() else {
            return false;
        };
        a.store(index, value, write);
    }
    true
}

unsafe extern "C" fn patchlib_array_fill(array: Handle, value: Handle) -> bool {
    // SAFETY: The SDK lends one element to fill a rooted array of that type.
    unsafe {
        let Some(a) = Array::view(array) else {
            return false;
        };
        if a.length == 0 || value.is_null() {
            return false;
        }
        let Some(write) = a.writer() else {
            return false;
        };
        for i in 0..a.length {
            a.store(i, value, write);
        }
    }
    true
}

pub(crate) unsafe extern "C" fn patchlib_array_resize(
    src: Handle,
    n: usize,
    default: Handle,
) -> Handle {
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(rank), Some(new)) = (api.rank, api.specific) else {
        return null_mut();
    };
    // SAFETY: The source and optional default remain rooted through allocation.
    // Unity creates a zeroed array of the same class. Only the common prefix
    // is copied, including when shrinking. Both arrays remain managed by Unity.
    unsafe {
        let Some(old) = Array::view(src) else {
            return null_mut();
        };
        if rank(old.class) != 1 || n > i32::MAX as usize / old.width {
            return null_mut();
        }
        let Some(write) = old.writer() else {
            return null_mut();
        };
        let Some(dest) = Array::view(new(old.class, n)) else {
            return null_mut();
        };
        if dest.length != n || dest.class != old.class || dest.width != old.width {
            return null_mut();
        }
        copy_resized(&dest, &old, default, write);
        dest.object
    }
}

unsafe fn copy_elements(
    dest: &Array,
    data: *const u8,
    count: usize,
    write: Option<Barrier>,
) -> bool {
    if data.is_null() || count > dest.length {
        return false;
    }
    // SAFETY: The caller lends count complete elements of dest.width bytes.
    // Array::view checked the total byte span. Unity requires a write barrier
    // for each managed reference, even when copying a contiguous region.
    unsafe {
        if write.is_some() {
            for i in 0..count {
                dest.store(i, data.add(i * dest.width).cast_mut().cast(), write);
            }
        } else {
            ptr::copy(data, dest.data, count * dest.width);
        }
    }
    true
}

pub(crate) unsafe extern "C" fn patchlib_array_copy_from_c(
    dest: Handle,
    src: *const c_void,
    count: usize,
) -> bool {
    // SAFETY: The SDK lends a live managed array and a matching C array.
    unsafe {
        let Some(dest) = Array::view(dest) else {
            return false;
        };
        let Some(write) = dest.writer() else {
            return false;
        };
        copy_elements(&dest, src.cast(), count, write)
    }
}

pub(crate) unsafe extern "C" fn patchlib_array_copy_to_c(
    dest: Handle,
    src: Handle,
    count: usize,
) -> bool {
    // SAFETY: The caller keeps the managed array rooted and the destination
    // writable for count elements. Borrowed references are not new GC roots.
    unsafe {
        let Some(src) = Array::view(src) else {
            return false;
        };
        if dest.is_null() || count > src.length {
            return false;
        }
        ptr::copy(src.data, dest.cast(), count * src.width);
        true
    }
}

unsafe extern "C" fn patchlib_array_copy(dest: Handle, src: Handle, count: usize) -> bool {
    if dest.is_null() || src.is_null() {
        return false;
    }
    if count == 0 {
        return true;
    }
    // SAFETY: The Loader lends two live arrays on the attached thread.
    // Check class identity as well as width to avoid storing incompatible
    // object references in another array with pointer-sized elements.
    unsafe {
        let (Some(dest), Some(src)) = (Array::view(dest), Array::view(src)) else {
            return false;
        };
        if count > src.length || src.class != dest.class || src.width != dest.width {
            return false;
        }
        let Some(write) = dest.writer() else {
            return false;
        };
        copy_elements(&dest, src.data, count, write)
    }
}

unsafe fn copy_resized(dest: &Array, old: &Array, default: Handle, write: Option<Barrier>) {
    let count = dest.length.min(old.length);
    // SAFETY: Resize verified the same class for both arrays and lends the
    // default element for the duration of the copy.
    unsafe {
        copy_elements(dest, old.data, count, write);
        if !default.is_null() {
            for i in count..dest.length {
                dest.store(i, default, write);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_alone_never_enables_data_writes() {
        extern "C" fn length(_: Handle) -> u32 {
            4
        }
        // SAFETY: The sole resolved address is the matching static length callback.
        unsafe {
            initialize(|name| {
                if name == c"il2cpp_array_length" {
                    length as Handle
                } else {
                    null_mut()
                }
            });
            assert!(symbol(b"patchlib_array_length").is_some());
            assert!(symbol(b"patchlib_array_set").is_none());
            assert!(symbol(b"patchlib_array_resize").is_none());
            assert!(patchlib_array_empty(null_mut()));
            assert_eq!(patchlib_array_length(ptr::dangling_mut()), 4);
        }
    }

    #[test]
    fn resize_preserves_only_the_common_prefix() {
        let mut source = [1_u32, 2, 3];
        let mut dest = [99_u32; 5];
        let mut default = 8_u32;
        let array = |data: &mut [u32]| Array {
            object: null_mut(),
            class: null_mut(),
            length: data.len(),
            width: size_of::<u32>(),
            data: data.as_mut_ptr().cast(),
        };
        let old = array(&mut source);
        // SAFETY: Both test buffers are live, disjoint and use plain u32 elements.
        unsafe {
            assert!(!copy_elements(&array(&mut dest[..1]), old.data, 2, None));
            assert_eq!(dest, [99; 5]);
            copy_resized(&array(&mut dest[..1]), &old, null_mut(), None);
            assert_eq!(dest, [1, 99, 99, 99, 99]);
            copy_resized(&array(&mut dest), &old, (&raw mut default).cast(), None);
            assert_eq!(dest, [1, 2, 3, 8, 8]);
        }
    }
}
