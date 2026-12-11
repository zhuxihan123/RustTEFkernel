use super::{API, Api, ClassIter, Handle, Name, c_char, c_int, null_mut};
use crate::sdk::{Vector, vector};
use std::ffi::CStr;
use std::ptr::{from_ref, null};

impl Api {
    pub(super) unsafe fn find_type(&self, namespace: Name, name: Name) -> Handle {
        if namespace.is_null() || name.is_null() {
            return null_mut();
        }
        let (Some(domain), Some(assemblies), Some(image), Some(class)) = (
            self.domain_get,
            self.domain_get_assemblies,
            self.assembly_get_image,
            self.class_from_name,
        ) else {
            return null_mut();
        };
        // SAFETY: The runtime lends an array of count assembly pointers to
        // this attached thread. Both names are valid C strings for the scan.
        unsafe {
            let domain = domain();
            if domain.is_null() {
                return null_mut();
            }
            let mut count = 0;
            let list = assemblies(domain, &mut count);
            if list.is_null() || count > isize::MAX as usize / size_of::<Handle>() {
                return null_mut();
            }
            for &assembly in std::slice::from_raw_parts(list, count) {
                if assembly.is_null() {
                    continue;
                }
                let image = image(assembly);
                if !image.is_null() {
                    let found = class(image, namespace, name);
                    if !found.is_null() {
                        return found;
                    }
                }
            }
        }
        null_mut()
    }
}

pub(super) extern "C" fn patchlib_is_valid(handle: Handle) -> bool {
    !handle.is_null()
}

pub(super) extern "C" fn patchlib_type_is_same(a: Handle, b: Handle) -> bool {
    a == b
}

pub(super) unsafe extern "C" fn patchlib_type_get_type(namespace: Name, name: Name) -> Handle {
    // SAFETY: Both names are borrowed from the SDK caller on this thread.
    API.get()
        .map_or(null_mut(), |api| unsafe { api.find_type(namespace, name) })
}

// Indexed by patch_type_t from include/patchlib/type.h. PATCH_STRUCT has
// neither a fixed width nor an associated System class.
pub(super) const BASIC: [(&CStr, usize); 15] = [
    (c"Void", 0),
    (c"SByte", 1),
    (c"Int16", 2),
    (c"Int32", 4),
    (c"Int64", 8),
    (c"Byte", 1),
    (c"UInt16", 2),
    (c"UInt32", 4),
    (c"UInt64", 8),
    (c"Boolean", 1),
    (c"Single", 4),
    (c"Double", 8),
    (c"IntPtr", size_of::<Handle>()),
    (c"Object", size_of::<Handle>()),
    (c"Char", 1),
];

pub(super) extern "C" fn get_size_from_patch_type(kind: c_int) -> usize {
    BASIC.get(kind as usize).map_or(0, |&(_, size)| size)
}

pub(super) unsafe extern "C" fn patchlib_get_basic_type(kind: c_int) -> Handle {
    let Some((name, _)) = BASIC.get(kind as usize) else {
        return null_mut();
    };
    // SAFETY: These names are static C strings, called on an attached thread.
    unsafe { patchlib_type_get_type(c"System".as_ptr(), name.as_ptr()) }
}

macro_rules! getter {
    ($sdk:ident, $runtime:ident, $result:ty) => {
        pub(super) unsafe extern "C" fn $sdk(handle: Handle) -> $result {
            if handle.is_null() {
                return null_mut();
            }
            let Some(get) = API.get().and_then(|api| api.$runtime) else {
                return null_mut();
            };
            // SAFETY: The caller lends a handle of the matching metadata kind.
            // The runtime retains the result, including managed instances.
            unsafe { get(handle) }
        }
    };
}

getter!(patchlib_type_get_name, class_get_name, Name);
getter!(patchlib_type_get_namespace, class_get_namespace, Name);
getter!(patchlib_type_get_parent, class_get_parent, Handle);
getter!(patchlib_type_new_instance, object_new, Handle);
getter!(patchlib_field_get_name, field_get_name, Name);
getter!(patchlib_method_get_name, method_get_name, Name);
getter!(patchlib_property_get_name, property_get_name, Name);
getter!(
    patchlib_property_get_get_method,
    property_get_get_method,
    Handle
);
getter!(
    patchlib_property_get_set_method,
    property_get_set_method,
    Handle
);

pub(super) unsafe extern "C" fn patchlib_type_get_full_name(ty: Handle) -> *mut c_char {
    if ty.is_null() {
        return null_mut();
    }
    // SAFETY: The class owns its NUL-terminated metadata. Join its borrowed
    // names in a fresh C allocation. The SDK caller frees only the result.
    unsafe {
        let ns = patchlib_type_get_namespace(ty);
        let name = patchlib_type_get_name(ty);
        let ns = if ns.is_null() {
            &[][..]
        } else {
            CStr::from_ptr(ns).to_bytes()
        };
        let name = if name.is_null() {
            c""
        } else {
            CStr::from_ptr(name)
        }
        .to_bytes_with_nul();
        let prefix = ns.len() + usize::from(!ns.is_empty());
        let Some(size) = prefix.checked_add(name.len()) else {
            return null_mut();
        };
        let out = libc::malloc(size).cast::<u8>();
        if out.is_null() {
            return null_mut();
        }
        if !ns.is_empty() {
            out.copy_from_nonoverlapping(ns.as_ptr(), ns.len());
            out.add(ns.len()).write(b'.');
        }
        out.add(prefix)
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        out.cast()
    }
}

pub(super) unsafe extern "C" fn patchlib_type_get_mono_type(ty: Handle) -> Handle {
    if ty.is_null() {
        return null_mut();
    }
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(get), Some(object)) = (api.class_get_type, api.type_get_object) else {
        return null_mut();
    };
    // SAFETY: Convert the borrowed class to its runtime descriptor without
    // assuming that descriptor lies at any fixed offset in the class.
    unsafe {
        let descriptor = get(ty);
        if descriptor.is_null() {
            null_mut()
        } else {
            object(descriptor)
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_type_get_field(ty: Handle, name: Name) -> Handle {
    if ty.is_null() || name.is_null() {
        return null_mut();
    }
    // SAFETY: The caller lends a class handle and C name for this lookup.
    API.get()
        .and_then(|api| api.class_get_field_from_name)
        .map_or(null_mut(), |get| unsafe { get(ty, name) })
}

pub(super) unsafe extern "C" fn patchlib_type_get_property(ty: Handle, name: Name) -> Handle {
    if ty.is_null() || name.is_null() {
        return null_mut();
    }
    // SAFETY: The caller lends a class handle and C name for this lookup.
    API.get()
        .and_then(|api| api.class_get_property_from_name)
        .map_or(null_mut(), |get| unsafe { get(ty, name) })
}

pub(super) unsafe extern "C" fn patchlib_type_get_method_by_param_count(
    ty: Handle,
    name: Name,
    count: c_int,
) -> Handle {
    if ty.is_null() || name.is_null() {
        return null_mut();
    }
    // SAFETY: The caller lends a class handle and C name for this lookup.
    API.get()
        .and_then(|api| api.class_get_method_from_name)
        .map_or(null_mut(), |get| unsafe { get(ty, name, count) })
}

unsafe fn enumerate(class: Handle, parents: bool, out: *mut Vector, next: ClassIter) -> bool {
    if class.is_null() || out.is_null() {
        return false;
    }
    let Some(parent) = API.get().and_then(|api| api.class_get_parent) else {
        return false;
    };
    // SAFETY: out is caller-owned, aligned SDK storage. The vector owns
    // copies of the pointers only. Start a fresh opaque cursor per class.
    unsafe {
        if !vector::tefstd_vector_init(out, size_of::<Handle>()) {
            return false;
        }
        let mut class = class;
        loop {
            let mut cursor = null_mut();
            loop {
                let item = next(class, &mut cursor);
                if item.is_null() {
                    break;
                }
                if !vector::tefstd_vector_push_back(out, from_ref(&item).cast()) {
                    return false;
                }
            }
            if !parents {
                break;
            }
            class = parent(class);
            if class.is_null() {
                break;
            }
        }
    }
    true
}

macro_rules! enumerator {
    ($sdk:ident, $runtime:ident) => {
        pub(super) unsafe extern "C" fn $sdk(
            class: Handle,
            parents: bool,
            out: *mut Vector,
        ) -> bool {
            let Some(next) = API.get().and_then(|api| api.$runtime) else {
                return false;
            };
            // SAFETY: The caller supplies a live class and writable SDK header.
            unsafe { enumerate(class, parents, out, next) }
        }
    };
}

enumerator!(patchlib_type_get_inner_types, class_get_nested_types);
enumerator!(patchlib_type_get_fields, class_get_fields);
enumerator!(patchlib_type_get_methods, class_get_methods);
enumerator!(patchlib_type_get_properties, class_get_properties);

unsafe fn find_named(
    ty: Handle,
    name: Name,
    next: ClassIter,
    get_name: unsafe extern "C" fn(Handle) -> Name,
    matches: impl Fn(Handle) -> bool,
) -> Handle {
    if ty.is_null() || name.is_null() {
        return null_mut();
    }
    let mut cursor = null_mut();
    // SAFETY: The caller supplies a live class and NUL-terminated name.
    // Iteration borrows each matching metadata item from the same domain.
    unsafe {
        loop {
            let entry = next(ty, &mut cursor);
            if entry.is_null() {
                return null_mut();
            }
            let candidate = get_name(entry);
            if !candidate.is_null() && libc::strcmp(candidate, name) == 0 && matches(entry) {
                return entry;
            }
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_type_get_inner_type(ty: Handle, name: Name) -> Handle {
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(next), Some(get)) = (api.class_get_nested_types, api.class_get_name) else {
        return null_mut();
    };
    // SAFETY: Both functions operate on class metadata, borrowed for this call.
    unsafe { find_named(ty, name, next, get, |_| true) }
}

pub(super) unsafe extern "C" fn patchlib_type_get_method(ty: Handle, name: Name) -> Handle {
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(next), Some(get)) = (api.class_get_methods, api.method_get_name) else {
        return null_mut();
    };
    // SAFETY: Match the first declared method in runtime enumeration order.
    unsafe { find_named(ty, name, next, get, |_| true) }
}

pub(super) unsafe extern "C" fn patchlib_type_get_method_by_signature(
    ty: Handle,
    name: Name,
    count: c_int,
    types: *const Handle,
    names: *const Name,
) -> Handle {
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(next), Some(get), Some(arity)) = (
        api.class_get_methods,
        api.method_get_name,
        api.method_get_param_count,
    ) else {
        return null_mut();
    };
    let Ok(count) = u32::try_from(count) else {
        return null_mut();
    };
    // SAFETY: Non-null arrays have count entries. Parameter names are null
    // wildcards or C strings. Metadata is borrowed during enumeration.
    unsafe {
        find_named(ty, name, next, get, |method| {
            if arity(method) != count {
                return false;
            }
            for i in 0..count {
                if !types.is_null() {
                    let (Some(param), Some(class)) = (api.method_get_param, api.class_from_type)
                    else {
                        return false;
                    };
                    let descriptor = param(method, i);
                    if descriptor.is_null() || class(descriptor) != *types.add(i as usize) {
                        return false;
                    }
                }
                if !names.is_null() {
                    let expected = *names.add(i as usize);
                    if !expected.is_null() {
                        let Some(get_name) = api.method_get_param_name else {
                            return false;
                        };
                        let actual = get_name(method, i);
                        if actual.is_null() || libc::strcmp(actual, expected) != 0 {
                            return false;
                        }
                    }
                }
            }
            true
        })
    }
}

pub(super) unsafe extern "C" fn patchlib_type_get_method_by_param_names(
    ty: Handle,
    name: Name,
    count: c_int,
    names: *const Name,
) -> Handle {
    // SAFETY: Same borrowed names as the signature call. Types are omitted.
    unsafe { patchlib_type_get_method_by_signature(ty, name, count, null(), names) }
}

pub(super) unsafe extern "C" fn patchlib_type_get_method_by_param_types(
    ty: Handle,
    name: Name,
    count: c_int,
    types: *const Handle,
) -> Handle {
    // SAFETY: Same borrowed types as the signature call. Names are omitted.
    unsafe { patchlib_type_get_method_by_signature(ty, name, count, types, null()) }
}
