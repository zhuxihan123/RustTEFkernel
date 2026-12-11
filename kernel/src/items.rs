use std::cmp::Ordering;
use std::ffi::{c_char, c_int};
use std::ptr;

#[repr(C)]
pub struct ItemPrefix {
    loader: *const c_char,
    mod_id: *const c_char,
    name: *const c_char,
    has_tooltip: bool,
    sacrifice_count: c_int,
    runtime_id: c_int,
}

unsafe extern "C" {
    fn strcmp(left: *const c_char, right: *const c_char) -> c_int;
}

unsafe fn compare_part(stored: *const c_char, key: *const c_char) -> Ordering {
    if stored == key {
        return Ordering::Equal;
    }
    if stored.is_null() {
        return Ordering::Less;
    }
    // SAFETY: Both strings are NUL-terminated SDK borrows for this call. Match
    // the original comparator without first measuring both strings with strlen.
    unsafe { strcmp(stored, key) }.cmp(&0)
}

struct RuntimeId(c_int);

impl RuntimeId {
    fn at(self, offset: usize) -> Option<Self> {
        self.0.checked_add(c_int::try_from(offset).ok()?).map(Self)
    }
}

/// # Safety
/// During initialization the caller grants exclusive access to an aligned
/// array of `len` registered SDK pointers and to their runtime_id fields.
/// The old C sort callback reorders only that array synchronously and never
/// unwinds. Handles and identity strings stay live until unregistration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rusttef_assign_item_ids(
    slots: *mut *mut ItemPrefix,
    len: usize,
    base: c_int,
    sort: unsafe extern "C" fn(*mut *mut ItemPrefix, usize),
) -> bool {
    if len == 0 {
        return true;
    }
    if slots.is_null() || base < 0 || RuntimeId(base).at(len - 1).is_none() {
        return false;
    }
    // SAFETY: Every slot is a live C handle accepted by register_item. The SDK
    // sorts its own array in place before Rust borrows the reordered slots.
    // The checked final ID guarantees every intermediate sum fits in c_int.
    unsafe {
        sort(slots, len);
        let items = std::slice::from_raw_parts(slots, len);
        for (offset, &item) in items.iter().enumerate() {
            (*item).runtime_id = base + offset as c_int;
        }
    }
    true
}

/// # Safety
/// The registry lends `len` pointer slots, their C handles and all NUL-terminated
/// strings on the caller thread. The returned pointer still belongs to the Loader.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rusttef_find_item(
    slots: *const *mut ItemPrefix,
    len: usize,
    sorted: bool,
    loader: *const c_char,
    mod_id: *const c_char,
    name: *const c_char,
) -> *mut ItemPrefix {
    if slots.is_null()
        || len == 0
        || len > c_int::MAX as usize
        || loader.is_null()
        || mod_id.is_null()
        || name.is_null()
    {
        return ptr::null_mut();
    }
    // SAFETY: All references are scoped to this synchronous call. An early or
    // late registration can leave the vector unsorted until the next assignment.
    unsafe {
        let items = std::slice::from_raw_parts(slots, len);
        let compare = |&item: &*mut ItemPrefix| {
            if item.is_null() {
                return Ordering::Less;
            }
            compare_part((*item).loader, loader)
                .then_with(|| compare_part((*item).mod_id, mod_id))
                .then_with(|| compare_part((*item).name, name))
        };
        let index = if sorted {
            items.binary_search_by(compare).ok()
        } else {
            items.iter().position(|item| compare(item).is_eq())
        };
        index
            .and_then(|i| items.get(i))
            .copied()
            .unwrap_or(ptr::null_mut())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of};

    #[test]
    fn item_prefix_matches_the_original_sdk() {
        assert_eq!(align_of::<ItemPrefix>(), 8);
        assert_eq!(offset_of!(ItemPrefix, loader), 0);
        assert_eq!(offset_of!(ItemPrefix, mod_id), 8);
        assert_eq!(offset_of!(ItemPrefix, name), 16);
        assert_eq!(offset_of!(ItemPrefix, runtime_id), 32);
    }

    #[test]
    fn id_overflow_is_rejected_before_sorting() {
        assert_eq!(RuntimeId(6000).at(45).unwrap().0, 6045);
        assert!(RuntimeId(c_int::MAX).at(1).is_none());
        assert!(RuntimeId(0).at(usize::MAX).is_none());
    }
}
