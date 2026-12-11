//! The SDK passes pointers to argument slots. Managed references must be
//! dereferenced exactly once by method_invoke_args, including generic arguments.
use super::*;
use crate::{arrays::*, sdk::Vector};

pub(super) fn slot<T>(v: &mut T) -> Handle {
    std::ptr::from_mut(v).cast()
}

pub(super) fn class(h: Handle) -> Handle {
    if h.is_null() {
        return null_mut();
    }
    // SAFETY: Internal callers pass live objects on the attached SDK thread.
    API.get()
        .and_then(|a| a.object_get_class)
        .map_or(null_mut(), |get| unsafe { get(h) })
}

pub(super) fn ty(ns: &CStr, name: &CStr) -> Handle {
    // SAFETY: Both names are terminated and borrowed only for this lookup.
    unsafe { metadata::patchlib_type_get_type(ns.as_ptr(), name.as_ptr()) }
}

pub(super) fn lookup(cls: Handle, name: &CStr, n: usize) -> Handle {
    // SAFETY: Borrowed metadata from this domain. Null classes are rejected.
    unsafe { metadata::patchlib_type_get_method_by_param_count(cls, name.as_ptr(), n as i32) }
}

pub(super) fn invoke(cls: Handle, h: Handle, name: &CStr, args: &[Handle], out: Handle) -> bool {
    let m = lookup(cls, name, args.len());
    // SAFETY: Internal callers provide SDK slots of the named method for the
    // duration of the synchronous invocation. A null output discards results.
    unsafe { method::patchlib_method_invoke_args(m, h, out, args.as_ptr()) }
}

pub(super) fn field(cls: Handle, name: &CStr) -> Handle {
    // SAFETY: Borrowed class and terminated field name from this domain.
    unsafe { metadata::patchlib_type_get_field(cls, name.as_ptr()) }
}
pub(super) fn read<T: Copy + Default>(cls: Handle, h: Handle, name: &CStr) -> Option<T> {
    let f = field(cls, name);
    // SAFETY: Internal users select primitive or object fields and match
    // their width. The runtime fills caller-owned storage synchronously.
    unsafe {
        if f.is_null() || field::patchlib_field_get_size(f) != size_of::<T>() {
            return None;
        }
        let mut v = T::default();
        field::patchlib_field_get_value(f, h, slot(&mut v));
        Some(v)
    }
}
pub(super) fn write<T: Copy>(cls: Handle, h: Handle, name: &CStr, mut value: T) -> bool {
    let f = field(cls, name);
    // SAFETY: Caller owns the correctly typed slot until the VM copies it.
    unsafe {
        if f.is_null() || field::patchlib_field_get_size(f) != size_of::<T>() {
            return false;
        }
        field::patchlib_field_set_value(f, h, slot(&mut value));
        true
    }
}
pub(super) fn create(cls: Handle, args: &[Handle]) -> Handle {
    let ctor = lookup(cls, c".ctor", args.len());
    let mut obj = null_mut();
    // SAFETY: The constructor receives one slot per declared parameter.
    if unsafe { method::patchlib_constructor_invoke(ctor, &mut obj, args.as_ptr()) } {
        obj
    } else {
        null_mut()
    }
}

pub(super) unsafe extern "C" fn patchlib_method_get_pointer(m: Handle) -> Handle {
    // SAFETY: Android MethodInfo starts with a native entry pointer in the
    // supported TEF build. Metadata lives as long as the domain.
    if m.is_null() {
        null_mut()
    } else {
        unsafe { m.cast::<Handle>().read() }
    }
}

// The Android SDK takes managed System.Type references in both vectors.
// LuaLoader has already called patchlib_type_get_mono_type for every element.
fn specialize(def: Handle, params: &[Handle], is_method: bool) -> Option<Handle> {
    let api = API.get()?;
    if def.is_null() || params.is_empty() {
        return None;
    }
    // SAFETY: Only runtime-owned class/method metadata is used. The new
    // managed Type[] stays live across the synchronous reflection call.
    unsafe {
        let mut array = patchlib_array_create(params.len(), ty(c"System", c"Type"));
        if array.is_null() {
            return None;
        }
        for (i, mut t) in params.iter().copied().enumerate() {
            if t.is_null() || !patchlib_array_set(array, i, slot(&mut t)) {
                return None;
            }
        }
        let (obj, name) = if is_method {
            (
                api.method_get_object?(def, api.method_get_class?(def)),
                c"MakeGenericMethod",
            )
        } else {
            (
                metadata::patchlib_type_get_mono_type(def),
                c"MakeGenericType",
            )
        };
        let mut result: Handle = null_mut();
        if !invoke(
            class(obj),
            obj,
            name,
            &[slot(&mut array)],
            slot(&mut result),
        ) || result.is_null()
        {
            return None;
        }
        Some(if is_method {
            api.method_get_from_reflection?(result)
        } else {
            api.class_from_system_type?(result)
        })
    }
}
pub(super) fn generic(def: Handle, params: &[Handle]) -> Handle {
    // Internal constructors take one or two Il2CppClass handles, unlike
    // the public vector ABI. Convert only this path to System.Type.
    let mut reflected = [null_mut(); 2];
    let Some(types) = reflected.get_mut(..params.len()) else {
        return null_mut();
    };
    for (t, &cls) in types.iter_mut().zip(params) {
        // SAFETY: Metadata was resolved in the current attached domain.
        *t = unsafe { metadata::patchlib_type_get_mono_type(cls) };
    }
    specialize(def, types, false).unwrap_or_default()
}

unsafe fn from_vector(def: Handle, v: *const Vector, is_method: bool) -> Handle {
    // SAFETY: Borrow the SDK vector for this call only. Validate element
    // width and length before reading aligned System.Type pointers.
    unsafe {
        let Some(v) = v.as_ref() else {
            return null_mut();
        };
        if v.data.is_null()
            || !v.data.cast::<Handle>().is_aligned()
            || v.elem_size != size_of::<Handle>()
            || v.size > v.capacity
            || v.size > u16::MAX as usize
        {
            return null_mut();
        }
        specialize(
            def,
            std::slice::from_raw_parts(v.data.cast(), v.size),
            is_method,
        )
        .unwrap_or_default()
    }
}
pub(super) unsafe extern "C" fn patchlib_type_make_generic_type(
    def: Handle,
    v: *const Vector,
) -> Handle {
    // SAFETY: Caller lends a vector of managed System.Type handles.
    unsafe { from_vector(def, v, false) }
}
pub(super) unsafe extern "C" fn patchlib_method_make_generic_instance(
    def: Handle,
    v: *const Vector,
) -> Handle {
    // SAFETY: Caller lends a vector of managed System.Type handles.
    unsafe { from_vector(def, v, true) }
}

fn collection(name: &CStr, types: &[Handle], capacity: usize) -> Handle {
    let Ok(mut cap) = i32::try_from(capacity) else {
        return null_mut();
    };
    let cls = generic(ty(c"System.Collections.Generic", name), types);
    // Both collections also have single-argument constructors accepting
    // objects. Select Int32 by metadata, never by arity alone.
    let int = ty(c"System", c"Int32");
    let mut out = null_mut();
    // SAFETY: The type vector and Int32 argument live through invocation.
    unsafe {
        let ctor =
            metadata::patchlib_type_get_method_by_param_types(cls, c".ctor".as_ptr(), 1, &int);
        if !method::patchlib_constructor_invoke(ctor, &mut out, [slot(&mut cap)].as_ptr()) {
            return null_mut();
        }
    }
    out
}
pub(super) extern "C" fn patchlib_list_create(n: usize, t: Handle) -> Handle {
    collection(c"List\x601", &[t], n)
}
pub(super) extern "C" fn patchlib_dictionary_create(k: Handle, v: Handle, n: usize) -> Handle {
    collection(c"Dictionary\x602", &[k, v], n)
}
pub(super) extern "C" fn patchlib_list_copy_from(h: Handle, a: Handle) -> bool {
    !a.is_null() && write(class(h), h, c"_items", a)
}
pub(super) extern "C" fn patchlib_list_get_array(h: Handle) -> Handle {
    read(class(h), h, c"_items").unwrap_or_default()
}
macro_rules! operation {
    ($f:ident,$name:expr $(,$arg:ident)*)=>{
        pub(super) extern "C" fn $f(h:Handle,$($arg:Handle),*)->bool{
            invoke(class(h),h,$name,&[$($arg),*],null_mut())
        }
    }
}
operation!(patchlib_list_add, c"Add", v);
operation!(patchlib_list_remove, c"Remove", v);
operation!(patchlib_list_clear, c"Clear");
operation!(patchlib_dictionary_add, c"Add", k, v);
operation!(patchlib_dictionary_set_value, c"set_Item", k, v);
operation!(patchlib_dictionary_remove, c"Remove", k);
operation!(patchlib_dictionary_clear, c"Clear");
pub(super) extern "C" fn patchlib_list_remove_at(h: Handle, i: usize) -> bool {
    let Ok(mut index) = i32::try_from(i) else {
        return false;
    };
    invoke(class(h), h, c"RemoveAt", &[slot(&mut index)], null_mut())
}
pub(super) extern "C" fn patchlib_dictionary_set_value_typed(
    h: Handle,
    cls: Handle,
    k: Handle,
    v: Handle,
) -> bool {
    !h.is_null() && invoke(cls, h, c"set_Item", &[k, v], null_mut())
}
pub(super) extern "C" fn patchlib_dictionary_get_value(h: Handle, k: Handle, out: Handle) -> bool {
    !out.is_null() && invoke(class(h), h, c"get_Item", &[k], out)
}
pub(super) extern "C" fn patchlib_dictionary_length(h: Handle) -> usize {
    let mut n = 0i32;
    invoke(class(h), h, c"get_Count", &[], slot(&mut n));
    n.max(0) as usize
}

pub(super) unsafe extern "C" fn patchlib_array_resize_dimension(
    src: Handle,
    axis: usize,
    n: usize,
    default: Handle,
) -> Handle {
    let cls = class(src);
    if cls.is_null() || axis > 1 || n == 0 || n > i32::MAX as usize {
        return null_mut();
    }
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(rank), Some(new)) = (api.class_get_rank, api.array_new_full) else {
        return null_mut();
    };
    // SAFETY: Only zero-based 2D arrays are accepted. Use managed dimensions,
    // not a guessed bounds layout. Copy through the array GC barrier.
    unsafe {
        if rank(cls) != 2 {
            return null_mut();
        }
        let array = ty(c"System", c"Array");
        let mut lengths = [0usize; 2];
        for (i, len) in lengths.iter_mut().enumerate() {
            let mut dim = i as i32;
            let mut value = 0i32;
            if !invoke(
                array,
                src,
                c"GetLowerBound",
                &[slot(&mut dim)],
                slot(&mut value),
            ) || value != 0
                || !invoke(
                    array,
                    src,
                    c"GetLength",
                    &[slot(&mut dim)],
                    slot(&mut value),
                )
                || value < 0
            {
                return null_mut();
            }
            *len = value as usize;
        }
        if lengths[axis] >= n {
            return src;
        }
        let [rows, cols] = lengths;
        lengths[axis] = n;
        if lengths[0].saturating_mul(lengths[1]) > i32::MAX as usize {
            return null_mut();
        }
        let dst = new(cls, lengths.as_mut_ptr(), null_mut());
        let w = patchlib_array_element_size(src);
        if dst.is_null() || w == 0 {
            return null_mut();
        }
        let mut buf = vec![0u8; w];
        for r in 0..lengths[0] {
            for c in 0..lengths[1] {
                let v = if r < rows && c < cols {
                    if !patchlib_array_at(src, r * cols + c, buf.as_mut_ptr().cast()) {
                        return null_mut();
                    }
                    buf.as_mut_ptr().cast()
                } else {
                    default
                };
                if !v.is_null() && !patchlib_array_set(dst, r * lengths[1] + c, v) {
                    return null_mut();
                }
            }
        }
        dst
    }
}
