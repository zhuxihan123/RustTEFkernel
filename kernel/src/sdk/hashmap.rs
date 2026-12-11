//! The C SDK exposes the bucket arrays and iteration order. Keep its FNV-1a
//! hash, linear probing and 75% growth threshold, including on updates.

use super::buffer_size;
use std::ffi::{c_char, c_void};
use std::ptr;

const OFFSET: u64 = 14_695_981_039_346_656_037;
const PRIME: u64 = 1_099_511_628_211;
const EMPTY: u8 = 0;
const LIVE: u8 = 1;
const DELETED: u8 = 2;

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hash_str(s: *const c_char) -> u64 {
    if s.is_null() {
        return 0;
    }
    let mut hash = OFFSET;
    let mut p = s.cast::<u8>();
    // SAFETY: The caller lends a NUL-terminated byte string for this scan.
    unsafe {
        while *p != 0 {
            hash = (hash ^ u64::from(*p)).wrapping_mul(PRIME);
            p = p.add(1);
        }
    }
    hash
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hash_mem(data: *const c_void, len: usize) -> u64 {
    if data.is_null() || len == 0 || len > isize::MAX as usize {
        return 0;
    }
    // SAFETY: The caller lends len initialized bytes until the hash is returned.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
    bytes
        .iter()
        .fold(OFFSET, |h, &b| (h ^ u64::from(b)).wrapping_mul(PRIME))
}

#[repr(C)]
#[derive(Default)]
pub(super) struct HashMap {
    keys: *mut c_void,
    values: *mut c_void,
    states: *mut u8,
    size: usize,
    capacity: usize,
    key_size: usize,
    value_size: usize,
}

#[repr(C)]
pub(super) struct Iter {
    map: *const HashMap,
    index: usize,
}

enum Slot {
    Present(usize),
    Vacant(usize),
}

impl HashMap {
    fn allocate(capacity: usize, key_size: usize, value_size: usize) -> Option<Self> {
        buffer_size(capacity, key_size)?;
        buffer_size(capacity, value_size)?;
        // SAFETY: Sizes are checked above. Each array is owned by this header
        // and is freed with the same allocator, including on partial failure.
        unsafe {
            let mut map = Self {
                keys: libc::calloc(capacity, key_size),
                values: libc::calloc(capacity, value_size),
                states: libc::calloc(capacity, 1).cast(),
                size: 0,
                capacity,
                key_size,
                value_size,
            };
            if map.keys.is_null() || map.values.is_null() || map.states.is_null() {
                tefstd_hashmap_free(&mut map);
                return None;
            }
            Some(map)
        }
    }

    fn key(&self, i: usize) -> *mut c_void {
        self.keys.wrapping_byte_add(i.wrapping_mul(self.key_size))
    }

    fn value(&self, i: usize) -> *mut c_void {
        self.values
            .wrapping_byte_add(i.wrapping_mul(self.value_size))
    }

    unsafe fn find(&self, key: *const c_void) -> Option<Slot> {
        if self.capacity == 0 || key.is_null() {
            return None;
        }
        let mut deleted = None;
        let mask = self.capacity - 1;
        // SAFETY: The initialized map has power-of-two capacity. Masked
        // indices are in bounds and the caller lends key_size readable bytes.
        unsafe {
            let start = tefstd_hash_mem(key, self.key_size) as usize & mask;
            for step in 0..self.capacity {
                let i = (start + step) & mask;
                match *self.states.add(i) {
                    EMPTY => return Some(Slot::Vacant(deleted.unwrap_or(i))),
                    DELETED if deleted.is_none() => deleted = Some(i),
                    LIVE if libc::memcmp(self.key(i), key, self.key_size) == 0 => {
                        return Some(Slot::Present(i));
                    }
                    _ => {}
                }
            }
        }
        // A full probe can still have free space after repeated deletions.
        deleted.map(Slot::Vacant)
    }

    unsafe fn insert(&mut self, key: *const c_void, value: *const c_void) -> bool {
        // SAFETY: find selects an in-bounds bucket. A Loader may pass a
        // borrowed value from this very table, including the target bucket.
        unsafe {
            let i = match self.find(key) {
                Some(Slot::Present(i)) => i,
                Some(Slot::Vacant(i)) => {
                    libc::memmove(self.key(i), key, self.key_size);
                    *self.states.add(i) = LIVE;
                    self.size += 1;
                    i
                }
                None => return false,
            };
            libc::memmove(self.value(i), value, self.value_size);
        }
        true
    }

    unsafe fn next_live(&self, start: usize) -> usize {
        // SAFETY: The map's state array has one byte per bucket.
        (start..self.capacity)
            .find(|&i| unsafe { *self.states.add(i) == LIVE })
            .unwrap_or(self.capacity)
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_init(
    map: *mut HashMap,
    key_size: usize,
    value_size: usize,
) -> bool {
    if map.is_null() || key_size == 0 || value_size == 0 {
        return false;
    }
    let table = HashMap::allocate(8, key_size, value_size);
    let ok = table.is_some();
    // SAFETY: The caller supplies aligned uninitialized SDK storage.
    unsafe { map.write(table.unwrap_or_default()) };
    ok
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_free(map: *mut HashMap) {
    // SAFETY: The caller has released outstanding borrows. The arrays are
    // uniquely owned C allocations or null after free.
    unsafe {
        if let Some(map) = map.as_mut() {
            libc::free(map.keys);
            libc::free(map.values);
            libc::free(map.states.cast());
            *map = HashMap::default();
        }
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_put(
    map: *mut HashMap,
    key: *const c_void,
    value: *const c_void,
) -> bool {
    if key.is_null() || value.is_null() {
        return false;
    }
    // SAFETY: The caller provides exclusive map access plus one key and
    // value. Keep old arrays alive until even an aliased input is copied.
    unsafe {
        let Some(map) = map.as_mut() else {
            return false;
        };
        if map.size < map.capacity / 4 * 3 {
            return map.insert(key, value);
        }
        let Some(mut bigger) =
            HashMap::allocate(map.capacity.saturating_mul(2), map.key_size, map.value_size)
        else {
            return false;
        };
        for i in 0..map.capacity {
            if *map.states.add(i) == LIVE && !bigger.insert(map.key(i), map.value(i)) {
                tefstd_hashmap_free(&mut bigger);
                return false;
            }
        }
        if !bigger.insert(key, value) {
            tefstd_hashmap_free(&mut bigger);
            return false;
        }
        tefstd_hashmap_free(map);
        *map = bigger;
    }
    true
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_get(
    map: *mut HashMap,
    key: *const c_void,
) -> *mut c_void {
    // SAFETY: The caller owns the map and key. Returned bytes are borrowed
    // from the live bucket until mutation or destruction.
    unsafe {
        let Some(map) = map.as_ref() else {
            return ptr::null_mut();
        };
        match map.find(key) {
            Some(Slot::Present(i)) => map.value(i),
            _ => ptr::null_mut(),
        }
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_del(map: *mut HashMap, key: *const c_void) -> bool {
    // SAFETY: The caller lends a writable map. find returns only live matches.
    unsafe {
        let Some(map) = map.as_mut() else {
            return false;
        };
        let Some(Slot::Present(i)) = map.find(key) else {
            return false;
        };
        *map.states.add(i) = DELETED;
        map.size -= 1;
    }
    true
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_has(
    map: *const HashMap,
    key: *const c_void,
) -> bool {
    // SAFETY: A non-null map and key are borrowed only for this lookup.
    unsafe {
        matches!(
            map.as_ref().and_then(|map| map.find(key)),
            Some(Slot::Present(_))
        )
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_len(map: *const HashMap) -> usize {
    // SAFETY: The caller lends a readable SDK header.
    unsafe { map.as_ref() }.map_or(0, |map| map.size)
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_clear(map: *mut HashMap) {
    // SAFETY: A live header exclusively owns capacity bytes of states.
    unsafe {
        if let Some(map) = map.as_mut() {
            if map.capacity > 0 {
                map.states.write_bytes(EMPTY, map.capacity);
            }
            map.size = 0;
        }
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_iter(map: *const HashMap) -> Iter {
    // SAFETY: The SDK caller retains the unmodified map during iteration.
    let index = unsafe { map.as_ref().map_or(0, |m| m.next_live(0)) };
    Iter { map, index }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn tefstd_hashmap_next(
    iter: *mut Iter,
    key_out: *mut c_void,
    value_out: *mut c_void,
) -> bool {
    // SAFETY: The caller owns the iterator, lends the unchanged map, and
    // provides optional outputs with space for one key and one value.
    unsafe {
        let Some(iter) = iter.as_mut() else {
            return false;
        };
        let Some(map) = iter.map.as_ref() else {
            return false;
        };
        let i = iter.index;
        if i >= map.capacity || *map.states.add(i) != LIVE {
            return false;
        }
        if !key_out.is_null() {
            libc::memmove(key_out, map.key(i), map.key_size);
        }
        if !value_out.is_null() {
            libc::memmove(value_out, map.value(i), map.value_size);
        }
        iter.index = map.next_live(i + 1);
    }
    true
}
