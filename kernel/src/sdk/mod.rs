//! Byte containers shared with legacy Loaders. The SDK structs belong to the
//! caller and have no Rust drop glue. Their buffers use the platform C allocator.
//! Callers keep headers aligned and live, serialize mutations, and supply the
//! declared number of initialized bytes per key, element and destination.

use std::ffi::c_void;

mod hashmap;
mod skipmap;
#[cfg(test)]
mod tests;
pub(crate) mod vector;

pub(crate) use vector::Vector;

/// runtime.c keys each loaded package by FNV-1a(id), then the SDK hashes the
/// native bytes of that u64 a second time. Iterate buckets only after all
/// inserts so that collisions, growth and duplicate replacement stay visible.
pub(crate) fn component_order(mut ids: Vec<String>) -> Vec<String> {
    use hashmap::*;
    use std::ptr;

    let mut table = HashMap::default();
    let mut ordered = Vec::with_capacity(ids.len());
    // SAFETY: The table copies only u64 hashes and usize indices, never
    // String values or borrowed pointers. Free the arrays after iteration.
    unsafe {
        if !tefstd_hashmap_init(&mut table, size_of::<u64>(), size_of::<usize>()) {
            return ordered;
        }
        for (index, id) in ids.iter().enumerate() {
            let key = tefstd_hash_mem(id.as_ptr().cast(), id.len());
            if !tefstd_hashmap_put(
                &mut table,
                ptr::from_ref(&key).cast(),
                ptr::from_ref(&index).cast(),
            ) {
                tefstd_hashmap_free(&mut table);
                return ordered;
            }
        }
        let mut iter = tefstd_hashmap_iter(&table);
        let mut index = 0usize;
        while tefstd_hashmap_next(&mut iter, ptr::null_mut(), ptr::from_mut(&mut index).cast()) {
            ordered.push(std::mem::take(&mut ids[index]));
        }
        tefstd_hashmap_free(&mut table);
    }
    ordered
}

// Resolve the SDK's function pointer variables once during Loader binding.
// Keep the exported identifier and its lookup name identical.
pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    macro_rules! bind {
        ($module:ident, $($function:ident),+ $(,)?) => {
            $(
                if name == stringify!($function).as_bytes() {
                    return Some($module::$function as *const c_void);
                }
            )+
        };
    }
    bind!(
        vector,
        tefstd_vector_init,
        tefstd_vector_destroy,
        tefstd_vector_push_back,
        tefstd_vector_pop_back,
        tefstd_vector_at,
        tefstd_vector_size,
        tefstd_vector_capacity,
        tefstd_vector_clear,
        tefstd_vector_reserve,
        tefstd_vector_erase,
        tefstd_vector_remove_value,
        tefstd_vector_init_from_array,
    );
    bind!(
        hashmap,
        tefstd_hash_str,
        tefstd_hash_mem,
        tefstd_hashmap_init,
        tefstd_hashmap_free,
        tefstd_hashmap_put,
        tefstd_hashmap_get,
        tefstd_hashmap_del,
        tefstd_hashmap_has,
        tefstd_hashmap_len,
        tefstd_hashmap_clear,
        tefstd_hashmap_iter,
        tefstd_hashmap_next,
    );
    bind!(
        skipmap,
        tefstd_skipmap_init,
        tefstd_skipmap_free,
        tefstd_skipmap_put,
        tefstd_skipmap_get,
        tefstd_skipmap_del,
        tefstd_skipmap_min,
        tefstd_skipmap_max,
        tefstd_skipmap_range,
        tefstd_skipmap_next,
    );
    None
}

fn buffer_size(count: usize, width: usize) -> Option<usize> {
    count
        .checked_mul(width)
        .filter(|&bytes| bytes > 0 && bytes <= isize::MAX as usize)
}
