use super::buffer_size;
use std::ffi::c_void;
use std::ptr;

#[repr(C)]
#[derive(Default)]
pub(crate) struct Vector {
    pub(crate) data: *mut c_void,
    pub(crate) size: usize,
    pub(crate) capacity: usize,
    pub(crate) elem_size: usize,
}

impl Vector {
    fn slot(&self, index: usize) -> *mut c_void {
        self.data
            .wrapping_byte_add(index.wrapping_mul(self.elem_size))
    }

    unsafe fn reserve(&mut self, capacity: usize) -> bool {
        let Some(bytes) = buffer_size(capacity, self.elem_size) else {
            return false;
        };
        if capacity <= self.capacity {
            return true;
        }
        // SAFETY: This header uniquely owns its malloc-compatible buffer. A
        // failed growth preserves both the old pointer and its capacity.
        let data = unsafe { libc::realloc(self.data, bytes) };
        if data.is_null() {
            return false;
        }
        self.data = data;
        self.capacity = capacity;
        true
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_init(vec: *mut Vector, elem_size: usize) -> bool {
    if vec.is_null() || elem_size == 0 {
        return false;
    }
    // SAFETY: init is given writable, possibly uninitialized SDK storage.
    unsafe {
        vec.write(Vector {
            elem_size,
            ..Vector::default()
        })
    };
    true
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_init_from_array(
    vec: *mut Vector,
    elem_size: usize,
    array: *mut c_void,
    len: usize,
) -> bool {
    if len != 0 && array.is_null() {
        return false;
    }
    // SAFETY: init initializes the caller's header. The nonempty source lends
    // len elements through this call. reserve checks len * elem_size.
    unsafe {
        if !tefstd_vector_init(vec, elem_size) {
            return false;
        }
        if len == 0 {
            return true;
        }
        if !(*vec).reserve(len) {
            return false;
        }
        libc::memcpy((*vec).data, array, len * elem_size);
        (*vec).size = len;
    }
    true
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_destroy(vec: *mut Vector) {
    // SAFETY: The caller owns this initialized header. Only its backing bytes
    // are freed, never the objects addressed by pointer-valued elements.
    unsafe {
        if let Some(vec) = vec.as_mut() {
            libc::free(vec.data);
            *vec = Vector::default();
        }
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_reserve(vec: *mut Vector, capacity: usize) -> bool {
    // SAFETY: The caller lends its initialized SDK header exclusively.
    unsafe { vec.as_mut().is_some_and(|vec| vec.reserve(capacity)) }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_push_back(
    vec: *mut Vector,
    mut elem: *const c_void,
) -> bool {
    // SAFETY: The header is exclusive and elem points to one initialized value.
    // If the source is a live slot, retain only its offset across reallocation.
    unsafe {
        let Some(vec) = vec.as_mut() else {
            return false;
        };
        if elem.is_null() || vec.elem_size == 0 {
            return false;
        }
        if vec.size == vec.capacity {
            let next = if vec.capacity == 0 {
                32
            } else {
                vec.capacity.saturating_mul(2)
            };
            let offset = elem.addr().wrapping_sub(vec.data.addr());
            if !vec.reserve(next) {
                return false;
            }
            if offset < vec.size * vec.elem_size {
                elem = vec.data.byte_add(offset);
            }
        }
        libc::memcpy(vec.slot(vec.size), elem, vec.elem_size);
        vec.size += 1;
    }
    true
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_pop_back(vec: *mut Vector, out: *mut c_void) -> bool {
    // SAFETY: The same live SDK header and optional output are lent to erase.
    unsafe {
        let Some(last) = tefstd_vector_size(vec).checked_sub(1) else {
            return false;
        };
        tefstd_vector_erase(vec, last, out)
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_at(vec: *const Vector, index: usize) -> *mut c_void {
    // SAFETY: The caller owns the vector. Returned slots expire upon mutation.
    let Some(vec) = (unsafe { vec.as_ref() }) else {
        return ptr::null_mut();
    };
    if index < vec.size {
        vec.slot(index)
    } else {
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_size(vec: *const Vector) -> usize {
    // SAFETY: The caller lends an aligned header for this read only.
    unsafe { vec.as_ref() }.map_or(0, |vec| vec.size)
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_capacity(vec: *const Vector) -> usize {
    // SAFETY: The caller lends an aligned header for this read only.
    unsafe { vec.as_ref() }.map_or(0, |vec| vec.capacity)
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_clear(vec: *mut Vector) {
    // SAFETY: The caller grants exclusive access to the SDK header.
    if let Some(vec) = unsafe { vec.as_mut() } {
        vec.size = 0;
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_erase(
    vec: *mut Vector,
    index: usize,
    out: *mut c_void,
) -> bool {
    // SAFETY: The caller grants exclusive access, including the optional
    // one-element output. All moves are bounded by the old initialized length.
    unsafe {
        let Some(vec) = vec.as_mut() else {
            return false;
        };
        if index >= vec.size {
            return false;
        }
        let slot = vec.slot(index);
        if !out.is_null() {
            libc::memmove(out, slot, vec.elem_size);
        }
        vec.size -= 1;
        if index < vec.size {
            libc::memmove(
                slot,
                vec.slot(index + 1),
                (vec.size - index) * vec.elem_size,
            );
        }
    }
    true
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn tefstd_vector_remove_value(
    vec: *mut Vector,
    value: *const c_void,
) -> bool {
    // SAFETY: The caller provides a live vector and an element-sized key.
    // Use the last match as a stable key even when the caller passed a slot.
    // Only the prefix is compacted before moving the remaining tail as a block.
    unsafe {
        let Some(vec) = vec.as_mut() else {
            return false;
        };
        if value.is_null() || vec.elem_size == 0 {
            return false;
        }
        let Some(last) = (0..vec.size)
            .rev()
            .find(|&i| libc::memcmp(vec.slot(i), value, vec.elem_size) == 0)
        else {
            return false;
        };
        let key = vec.slot(last);
        let mut kept = 0;
        for read in 0..last {
            let current = vec.slot(read);
            if libc::memcmp(current, key, vec.elem_size) == 0 {
                continue;
            }
            if read != kept {
                libc::memcpy(vec.slot(kept), current, vec.elem_size);
            }
            kept += 1;
        }
        let tail = vec.size - last - 1;
        if tail != 0 {
            libc::memmove(vec.slot(kept), vec.slot(last + 1), tail * vec.elem_size);
        }
        vec.size = kept + tail;
        true
    }
}
