use super::{API, Api, Handle, c_int, metadata::BASIC, null_mut};
use crate::sdk::{Vector, vector::*};
use std::{ffi::CStr, ptr};

pub(super) unsafe extern "C" fn patchlib_object_root(object: Handle) -> Handle {
    if object.is_null() {
        return null_mut();
    }
    // SAFETY: The attached caller lends a live object. The SDK receives an
    // opaque GC token, never dereferenced, to release via object_unroot.
    API.get()
        .and_then(|a| a.gchandle_new)
        .map_or(null_mut(), |new| unsafe { new(object, false) })
}

pub(super) unsafe extern "C" fn patchlib_object_unroot(root: Handle) {
    if !root.is_null()
        && let Some(free) = API.get().and_then(|a| a.gchandle_free)
    {
        // SAFETY: Caller transfers a live token once to its owning runtime.
        unsafe { free(root) };
    }
}

impl Api {
    // Maps il2cpp_type_enum_t to the original SDK patch_type_t. The field
    // interface reports user structs as pointers, methods report PATCH_STRUCT.
    pub(super) unsafe fn patch_type(&self, ty: Handle, method: bool) -> Option<c_int> {
        if ty.is_null() {
            return None;
        }
        // SAFETY: IL2CPP owns the descriptor, class and their metadata names.
        unsafe {
            if method && self.type_is_byref?(ty) {
                return Some(12);
            }
            Some(match self.type_get_type?(ty) {
                0x01 => 0,
                0x02 => 9,
                0x03 => 14,
                0x04 => 1,
                0x06 => 2,
                0x08 | 0x55 => 3,
                0x0a => 4,
                0x05 => 5,
                0x07 => 6,
                0x09 => 7,
                0x0b => 8,
                0x0c => 10,
                0x0d => 11,
                0x0f => 12,
                0x18 | 0x19 if !method => 12,
                0x11 => {
                    let class = self.class_from_type?(ty);
                    if class.is_null() {
                        return None;
                    }
                    if self.class_is_enum?(class) {
                        return Some(3);
                    }
                    let ns = self.class_get_namespace?(class);
                    let name = self.class_get_name?(class);
                    if !ns.is_null() && !name.is_null() && CStr::from_ptr(ns) == c"System" {
                        let name = CStr::from_ptr(name);
                        if name == c"UIntPtr" {
                            return Some(12);
                        }
                        if let Some(index) = BASIC.iter().position(|&(s, _)| s == name) {
                            return Some(index as c_int);
                        }
                    }
                    if method { 15 } else { 12 }
                }
                _ => 13,
            })
        }
    }

    pub(super) unsafe fn argument(&self, ty: Handle, slot: Handle, method: bool) -> Option<Handle> {
        if ty.is_null() || slot.is_null() {
            return None;
        }
        // SAFETY: Caller lends one correctly sized argument slot. Only pointer
        // and reference slots are read as handles. Struct storage is borrowed.
        unsafe {
            let indirect = method && self.type_is_byref?(ty)
                || match self.type_get_type?(ty) {
                    0x0e | 0x0f | 0x12 | 0x14 | 0x1b | 0x1c | 0x1d => true,
                    0x15 => {
                        let class = self.class_from_type?(ty);
                        if class.is_null() {
                            return None;
                        }
                        !self.class_is_valuetype?(class)
                    }
                    0x02..=0x0d | 0x11 | 0x18 | 0x19 | 0x55 => false,
                    _ => return None,
                };
            Some(if indirect {
                slot.cast::<Handle>().read_unaligned()
            } else {
                slot
            })
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_method_get_token(method: Handle) -> c_int {
    if method.is_null() {
        return 0;
    }
    // SAFETY: The caller lends a runtime MethodInfo for this read.
    API.get()
        .and_then(|a| a.method_get_token)
        .map_or(0, |f| unsafe { f(method) as c_int })
}

pub(super) unsafe extern "C" fn patchlib_method_get_param_count(method: Handle) -> c_int {
    if method.is_null() {
        return -1;
    }
    // SAFETY: The caller lends a runtime MethodInfo for this read.
    API.get()
        .and_then(|a| a.method_get_param_count)
        .map_or(-1, |f| unsafe { f(method) as c_int })
}

pub(super) unsafe extern "C" fn patchlib_method_is_instance(method: Handle) -> bool {
    // SAFETY: The caller lends a runtime MethodInfo for this read.
    !method.is_null()
        && API
            .get()
            .and_then(|a| a.method_is_instance)
            .is_some_and(|f| unsafe { f(method) })
}

pub(super) unsafe extern "C" fn patchlib_method_is_static(method: Handle) -> bool {
    // SAFETY: Same metadata contract as the SDK instance predicate.
    !unsafe { patchlib_method_is_instance(method) }
}

pub(super) unsafe extern "C" fn patchlib_method_get_return_type(method: Handle) -> c_int {
    if method.is_null() {
        return 0;
    }
    let Some(api) = API.get() else { return 0 };
    // SAFETY: Both metadata handles remain live in this domain.
    unsafe {
        api.method_get_return_type
            .and_then(|get| api.patch_type(get(method), true))
            .unwrap_or(0)
    }
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Signature {
    pub(super) method: Handle,
    pub(super) is_instance: bool,
    pub(super) return_type: c_int,
    pub(super) arg_types: Vector,
    pub(super) arg_names: Vector,
    pub(super) token: c_int,
    pub(super) arg_type_handles: Vector,
    pub(super) return_type_handle: Handle,
}

pub(super) unsafe extern "C" fn patchlib_method_signature_free(out: *mut Signature) -> bool {
    // SAFETY: The caller owns all three buffers. Their contents are borrowed
    // metadata and must not be released individually on Android.
    unsafe {
        let Some(sig) = out.as_mut() else {
            return false;
        };
        tefstd_vector_destroy(&mut sig.arg_types);
        tefstd_vector_destroy(&mut sig.arg_names);
        tefstd_vector_destroy(&mut sig.arg_type_handles);
        *sig = Signature::default();
    }
    true
}

pub(super) unsafe extern "C" fn patchlib_method_get_signature(
    method: Handle,
    out: *mut Signature,
) -> bool {
    if method.is_null() || out.is_null() {
        return false;
    }
    let Some(api) = API.get() else { return false };
    let (Some(ret), Some(param), Some(name), Some(class)) = (
        api.method_get_return_type,
        api.method_get_param,
        api.method_get_param_name,
        api.class_from_type,
    ) else {
        return false;
    };
    // SAFETY: The caller provides aligned output storage. Publish the vectors
    // only after copying every argument or free the partial result locally.
    unsafe {
        let count = patchlib_method_get_param_count(method);
        let ty = ret(method);
        let Some(return_type) = api.patch_type(ty, true) else {
            return false;
        };
        if count < 0 {
            return false;
        }
        let mut sig = Signature {
            method,
            return_type,
            return_type_handle: class(ty),
            token: patchlib_method_get_token(method),
            is_instance: patchlib_method_is_instance(method),
            ..Signature::default()
        };
        tefstd_vector_init(&mut sig.arg_types, size_of::<c_int>());
        tefstd_vector_init(&mut sig.arg_names, size_of::<Handle>());
        tefstd_vector_init(&mut sig.arg_type_handles, size_of::<Handle>());
        for i in 0..count as u32 {
            let ty = param(method, i);
            let Some(kind) = api.patch_type(ty, true) else {
                patchlib_method_signature_free(&mut sig);
                return false;
            };
            let parameter = class(ty);
            let label = name(method, i);
            if !tefstd_vector_push_back(&mut sig.arg_types, ptr::from_ref(&kind).cast())
                || !tefstd_vector_push_back(&mut sig.arg_names, ptr::from_ref(&label).cast())
                || !tefstd_vector_push_back(
                    &mut sig.arg_type_handles,
                    ptr::from_ref(&parameter).cast(),
                )
            {
                patchlib_method_signature_free(&mut sig);
                return false;
            }
        }
        out.write(sig);
    }
    true
}

enum Return {
    Ignore,
    Reference,
    Value(usize),
}

impl Api {
    unsafe fn return_layout(&self, method: Handle) -> Option<Return> {
        // SAFETY: All descriptors come from this method's runtime. Check the
        // result ABI before invoking anything with observable side effects.
        unsafe {
            let ty = self.method_get_return_type?(method);
            if ty.is_null() || self.type_is_byref?(ty) {
                return None;
            }
            let kind = self.type_get_type?(ty);
            if kind == 1 {
                return Some(Return::Ignore);
            }
            let class = self.class_from_type?(ty);
            if class.is_null() {
                return None;
            }
            if !self.class_is_valuetype?(class) {
                return Some(Return::Reference);
            }
            // The SDK describes generic instantiations as object slots.
            // Never copy a boxed generic value into a pointer-sized slot.
            if kind == 0x15 {
                return None;
            }
            let width = self.class_value_size?(class, null_mut());
            (width > 0).then_some(Return::Value(width as usize))
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_method_invoke_args(
    method: Handle,
    instance: Handle,
    out: Handle,
    args: *const Handle,
) -> bool {
    if method.is_null() {
        return false;
    }
    let Some(api) = API.get() else { return false };
    let (Some(invoke), Some(param)) = (api.runtime_invoke, api.method_get_param) else {
        return false;
    };
    // SAFETY: The attached caller keeps the instance, argument slots and
    // optional result storage live. IL2CPP owns any boxed result or exception.
    unsafe {
        let instance = if patchlib_method_is_instance(method) {
            if instance.is_null() {
                return false;
            }
            instance
        } else {
            null_mut()
        };
        let Ok(count) = usize::try_from(patchlib_method_get_param_count(method)) else {
            return false;
        };
        if count != 0 && args.is_null() {
            return false;
        }
        let mut small = [null_mut(); 8];
        let mut heap = Vec::new();
        let params = if count <= small.len() {
            &mut small[..count]
        } else {
            if heap.try_reserve_exact(count).is_err() {
                return false;
            }
            heap.resize(count, null_mut());
            &mut heap[..]
        };
        for (i, slot) in params.iter_mut().enumerate() {
            let Some(value) = api.argument(param(method, i as u32), *args.add(i), true) else {
                return false;
            };
            *slot = value;
        }
        let layout = if out.is_null() {
            Return::Ignore
        } else {
            let Some(layout) = api.return_layout(method) else {
                return false;
            };
            layout
        };
        let mut exception = null_mut();
        let argv = if count == 0 {
            null_mut()
        } else {
            params.as_mut_ptr()
        };
        let result = invoke(method, instance, argv, &mut exception);
        if !exception.is_null() {
            return false;
        }
        match layout {
            Return::Ignore => (),
            Return::Reference => out.cast::<Handle>().write_unaligned(result),
            Return::Value(width) => {
                let Some(unbox) = api.object_unbox else {
                    return false;
                };
                if result.is_null() {
                    return false;
                }
                let data = unbox(result);
                if data.is_null() {
                    return false;
                }
                libc::memmove(out, data, width);
            }
        }
        true
    }
}

pub(super) unsafe extern "C" fn patchlib_constructor_invoke(
    method: Handle,
    out: *mut Handle,
    args: *const Handle,
) -> bool {
    if method.is_null() || out.is_null() {
        return false;
    }
    let Some(api) = API.get() else { return false };
    let (Some(class), Some(new)) = (api.method_get_class, api.object_new) else {
        return false;
    };
    // SAFETY: The runtime supplies the constructor's declaring class. The
    // caller lends writable handle storage and the arguments for this call.
    unsafe {
        let class = class(method);
        if class.is_null() {
            return false;
        }
        let object = new(class);
        out.write(object);
        !object.is_null() && patchlib_method_invoke_args(method, object, null_mut(), args)
    }
}
