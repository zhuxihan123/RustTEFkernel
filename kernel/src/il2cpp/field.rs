use super::{API, Api, Handle, c_int, null_mut};

const STATIC: c_int = 0x10;
const LITERAL: c_int = 0x40;
const THREAD_LOCAL: usize = usize::MAX;

pub(super) unsafe extern "C" fn patchlib_field_get_type(field: Handle) -> c_int {
    let Some(api) = API.get() else { return 0 };
    // SAFETY: The attached caller lends its field descriptor for this lookup.
    unsafe {
        let Some((ty, _)) = api.field_kind(field) else {
            return 0;
        };
        api.patch_type(ty, false).unwrap_or(0)
    }
}

pub(super) unsafe extern "C" fn patchlib_field_set_value(
    field: Handle,
    instance: Handle,
    value: Handle,
) {
    let Some(api) = API.get() else { return };
    if value.is_null() {
        return;
    }
    // SAFETY: The SDK lends a value slot. IL2CPP takes object references
    // directly and value types by address. Its setters retain GC barriers.
    unsafe {
        let (Some(flags), Some(offset)) = (flags(field), api.field_get_offset) else {
            return;
        };
        if flags & LITERAL != 0 || offset(field) == THREAD_LOCAL {
            return;
        }
        let Some((ty, _)) = api.field_kind(field) else {
            return;
        };
        let Some(value) = api.argument(ty, value, false) else {
            return;
        };
        if flags & STATIC != 0 {
            if let Some(set) = api.field_static_set_value {
                set(field, value);
            }
        } else if !instance.is_null()
            && let Some(set) = api.field_set_value
        {
            set(instance, field, value);
        }
    }
}

impl Api {
    unsafe fn field_kind(&self, field: Handle) -> Option<(Handle, c_int)> {
        if field.is_null() {
            return None;
        }
        // SAFETY: The caller supplies a live FieldInfo on an attached thread.
        // The runtime owns the returned type descriptor.
        unsafe {
            let ty = self.field_get_type?(field);
            if ty.is_null() {
                return None;
            }
            Some((ty, self.type_get_type?(ty)))
        }
    }

    pub(super) unsafe fn read_count(&self, class: Handle) -> Option<i32> {
        // SAFETY: Class, field and descriptor all come from the same domain.
        // Restrict the write to a matching native integer according to the
        // il2cpp_type_enum_t tags. Never write to game memory.
        unsafe {
            let field = self.class_get_field_from_name?(class, c"Count".as_ptr());
            let (_, kind) = self.field_kind(field)?;
            let flags = self.field_get_flags?(field);
            if flags & STATIC == 0 || !matches!(kind, 0x04..=0x0b) {
                return None;
            }
            let read = self.field_static_get_value?;
            if flags & LITERAL == 0 {
                self.runtime_class_init?(class);
            }
            let mut value = 0u64;
            read(field, std::ptr::from_mut(&mut value).cast());
            let bytes = value.to_ne_bytes();
            let count = match kind {
                0x04 => i32::from(bytes[0] as i8),
                0x05 => i32::from(bytes[0]),
                0x06 => i32::from(i16::from_ne_bytes(bytes[..2].try_into().ok()?)),
                0x07 => i32::from(u16::from_ne_bytes(bytes[..2].try_into().ok()?)),
                0x08 => i32::from_ne_bytes(bytes[..4].try_into().ok()?),
                0x09 => i32::try_from(u32::from_ne_bytes(bytes[..4].try_into().ok()?)).ok()?,
                0x0a | 0x0b => i32::try_from(value).ok()?,
                _ => return None,
            };
            (count > 0).then_some(count)
        }
    }
}

unsafe fn flags(field: Handle) -> Option<c_int> {
    if field.is_null() {
        return None;
    }
    // SAFETY: The SDK caller lends a valid FieldInfo for the duration.
    Some(unsafe { API.get()?.field_get_flags?(field) })
}

pub(super) unsafe extern "C" fn patchlib_field_is_static(field: Handle) -> bool {
    // SAFETY: FieldInfo is borrowed from the caller's domain.
    unsafe { flags(field) }.is_some_and(|f| f & STATIC != 0)
}

pub(super) unsafe extern "C" fn patchlib_field_is_instance(field: Handle) -> bool {
    // SAFETY: Same FieldInfo contract. Legacy is_instance negates is_static.
    !unsafe { patchlib_field_is_static(field) }
}

pub(super) unsafe extern "C" fn patchlib_field_is_const(field: Handle) -> bool {
    // SAFETY: FieldInfo is borrowed from the caller's domain.
    unsafe { flags(field) }.is_some_and(|f| f & LITERAL != 0)
}

pub(super) unsafe extern "C" fn patchlib_field_is_thread_static(field: Handle) -> bool {
    // SAFETY: The SDK field is borrowed for this metadata read only.
    !field.is_null()
        && API
            .get()
            .and_then(|api| api.field_get_offset)
            .is_some_and(|offset| unsafe { offset(field) == THREAD_LOCAL })
}

pub(super) unsafe extern "C" fn patchlib_field_get_type_handle(field: Handle) -> Handle {
    if field.is_null() {
        return null_mut();
    }
    let Some(api) = API.get() else {
        return null_mut();
    };
    let (Some(get_type), Some(class)) = (api.field_get_type, api.class_from_type) else {
        return null_mut();
    };
    // SAFETY: The attached thread borrows both metadata handles from IL2CPP.
    unsafe {
        let ty = get_type(field);
        if ty.is_null() { null_mut() } else { class(ty) }
    }
}

pub(super) unsafe extern "C" fn patchlib_field_get_size(field: Handle) -> usize {
    let Some(api) = API.get() else { return 0 };
    // SAFETY: Field/type/class belong to the caller's domain. Use runtime
    // metadata for value-type width. Preserve the SDK's Char result (4).
    unsafe {
        let Some((ty, kind)) = api.field_kind(field) else {
            return 0;
        };
        match kind {
            0x02 | 0x04 | 0x05 => 1,
            0x06 | 0x07 => 2,
            0x03 | 0x08 | 0x09 | 0x0c => 4,
            0x0a | 0x0b | 0x0d => 8,
            0x11 => {
                let (Some(class), Some(size)) = (api.class_from_type, api.class_value_size) else {
                    return 0;
                };
                let class = class(ty);
                if class.is_null() {
                    return 0;
                }
                usize::try_from(size(class, null_mut())).unwrap_or(0)
            }
            _ => size_of::<Handle>(),
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_field_get_value(
    field: Handle,
    instance: Handle,
    out: Handle,
) {
    if out.is_null() {
        return;
    }
    let Some(api) = API.get() else { return };
    // SAFETY: The caller lends the field, a matching live object when
    // needed, and writable storage for the field's managed representation.
    unsafe {
        let Some(flags) = flags(field) else { return };
        if flags & (STATIC | LITERAL) != 0 {
            if let Some(read) = api.field_static_get_value {
                read(field, out);
            }
        } else if !instance.is_null()
            && let Some(read) = api.field_get_value
        {
            read(instance, field, out);
        }
    }
}

pub(super) unsafe extern "C" fn patchlib_field_get_pointer(
    field: Handle,
    instance: Handle,
) -> Handle {
    let Some(api) = API.get() else {
        return null_mut();
    };
    // SAFETY: Both offset and storage come from the current domain. Callers
    // keep the matching object rooted for the lifetime of this borrowed slot.
    unsafe {
        let (Some(flags), Some(offset)) = (flags(field), api.field_get_offset) else {
            return null_mut();
        };
        let offset = offset(field);
        if flags & LITERAL != 0 || offset == THREAD_LOCAL {
            return null_mut();
        }
        let base = if flags & STATIC != 0 {
            let (Some(parent), Some(data)) =
                (api.field_get_parent, api.class_get_static_field_data)
            else {
                return null_mut();
            };
            let class = parent(field);
            if class.is_null() {
                return null_mut();
            }
            data(class)
        } else {
            instance
        };
        if base.is_null() {
            null_mut()
        } else {
            base.wrapping_byte_add(offset)
        }
    }
}
