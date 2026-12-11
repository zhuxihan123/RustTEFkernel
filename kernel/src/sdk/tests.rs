use super::{hashmap::*, skipmap::*, symbol, vector::*};
use std::ffi::c_void;
use std::ptr::{from_mut, from_ref, null, null_mut};

#[test]
#[cfg(target_endian = "little")]
fn component_order_follows_double_hash_and_resize() {
    let ids = |s: &str| s.split(' ').map(String::from).collect();
    assert_eq!(
        super::component_order(ids("d c a d b")),
        ["a", "b", "d", "c"]
    );
    assert_eq!(
        super::component_order(ids("a b c d e f g h g")),
        ["h", "f", "g", "c", "a", "b", "d", "e"]
    );
}

fn byte(b: &u8) -> *const c_void {
    from_ref(b).cast()
}

#[test]
fn sdk_layout_and_binding() {
    let word = size_of::<usize>();
    assert_eq!(size_of::<Vector>(), 4 * word);
    assert_eq!(size_of::<HashMap>(), 7 * word);
    assert_eq!(size_of::<SkipMap>(), 5 * word);
    assert_eq!(
        symbol(b"tefstd_vector_at"),
        Some(tefstd_vector_at as *const c_void)
    );
    assert_eq!(
        symbol(b"tefstd_hash_mem"),
        Some(tefstd_hash_mem as *const c_void)
    );
    assert_eq!(
        symbol(b"tefstd_skipmap_range"),
        Some(tefstd_skipmap_range as *const c_void)
    );
    assert!(symbol(b"tefstd_vector_at\0").is_none());
}

#[test]
fn vector_copies_elements_and_handles_internal_sources() {
    let mut v = Vector::default();
    let mut array = [2u8, 4, 2, 1, 3];
    let mut out = 0u8;
    // SAFETY: All slots and outputs are one byte. The header lives until
    // destruction. Each borrowed slot is used only for the next operation.
    unsafe {
        assert!(!tefstd_vector_init(&mut v, 0));
        assert!(tefstd_vector_init_from_array(
            &mut v,
            1,
            array.as_mut_ptr().cast(),
            array.len()
        ));
        array.fill(5);
        let first = tefstd_vector_at(&v, 0);
        assert!(tefstd_vector_push_back(&mut v, first));
        assert_eq!(tefstd_vector_capacity(&v), 10);
        let first = tefstd_vector_at(&v, 0);
        assert!(tefstd_vector_remove_value(&mut v, first));
        assert_eq!(
            std::slice::from_raw_parts(v.data.cast::<u8>(), v.size),
            &[4, 1, 3]
        );
        assert!(!tefstd_vector_reserve(&mut v, usize::MAX));
        assert!(tefstd_vector_erase(&mut v, 1, from_mut(&mut out).cast()));
        assert_eq!(out, 1);
        assert!(tefstd_vector_pop_back(&mut v, from_mut(&mut out).cast()));
        assert_eq!(out, 3);
        assert!(tefstd_vector_at(&v, 1).is_null());
        tefstd_vector_clear(&mut v);
        assert!(!tefstd_vector_pop_back(&mut v, null_mut()));
        tefstd_vector_destroy(&mut v);
        assert!(v.data.is_null());
    }
}

#[test]
fn hash_vectors_and_table_growth() {
    let mut map = HashMap::default();
    // SAFETY: All keys and values are one byte. String literals include
    // their terminator. No iterator or borrowed value is reused after growth.
    unsafe {
        assert_eq!(tefstd_hash_str(c"".as_ptr()), 0xcbf29ce484222325);
        assert_eq!(tefstd_hash_mem(byte(&0), 0), 0);
        assert_eq!(tefstd_hash_str(c"hello".as_ptr()), 0xa430d84680aabd0b);
        assert_eq!(
            tefstd_hash_mem(c"hello".as_ptr().cast(), 5),
            0xa430d84680aabd0b
        );
        assert!(!tefstd_hashmap_init(&mut map, usize::MAX, 1));
        assert!(tefstd_hashmap_init(&mut map, 1, 1));
        for i in 0..8 {
            assert!(tefstd_hashmap_put(&mut map, byte(&i), byte(&i)));
            assert!(tefstd_hashmap_del(&mut map, byte(&i)));
        }
        for i in 0..6 {
            assert!(tefstd_hashmap_put(&mut map, byte(&i), byte(&i)));
        }
        let stored = tefstd_hashmap_get(&mut map, byte(&4));
        assert!(tefstd_hashmap_put(&mut map, byte(&6), stored));
        assert_eq!(*tefstd_hashmap_get(&mut map, byte(&6)).cast::<u8>(), 4);
        assert!(tefstd_hashmap_put(&mut map, byte(&6), byte(&7)));
        assert_eq!(tefstd_hashmap_len(&map), 7);
        let mut iter = tefstd_hashmap_iter(&map);
        let mut entries = Vec::new();
        let mut k = 0u8;
        let mut v = 0u8;
        while tefstd_hashmap_next(&mut iter, from_mut(&mut k).cast(), from_mut(&mut v).cast()) {
            entries.push((k, v));
        }
        assert_eq!(
            entries,
            [(5, 5), (3, 3), (4, 4), (2, 2), (6, 7), (1, 1), (0, 0)]
        );
        tefstd_hashmap_clear(&mut map);
        assert!(!tefstd_hashmap_has(&map, byte(&6)));
        tefstd_hashmap_free(&mut map);
    }
}

#[test]
fn skipmap_writes_final_value_before_returning_false() {
    let mut map = SkipMap::default();
    let mut out = 0u8;
    // SAFETY: All keys and values have one byte. Each range is exhausted
    // before modifying the map, releasing the iterator's upper bound.
    unsafe {
        assert!(tefstd_skipmap_init(&mut map, 1, 1));
        for i in [3, 1, 5, 4] {
            assert!(tefstd_skipmap_put(&mut map, byte(&i), byte(&i)));
        }
        assert!(tefstd_skipmap_put(&mut map, byte(&4), byte(&8)));
        assert_eq!(*tefstd_skipmap_min(&mut map).cast::<u8>(), 1);
        assert_eq!(*tefstd_skipmap_max(&mut map).cast::<u8>(), 5);
        let mut range = tefstd_skipmap_range(&mut map, byte(&2), byte(&4), true);
        assert!(tefstd_skipmap_next(
            &mut range,
            null_mut(),
            from_mut(&mut out).cast()
        ));
        assert_eq!(out, 3);
        assert!(!tefstd_skipmap_next(
            &mut range,
            null_mut(),
            from_mut(&mut out).cast()
        ));
        assert_eq!(out, 8);
        let mut range = tefstd_skipmap_range(&mut map, null(), byte(&3), false);
        assert!(!tefstd_skipmap_next(
            &mut range,
            null_mut(),
            from_mut(&mut out).cast()
        ));
        assert_eq!(out, 1);
        assert!(tefstd_skipmap_del(&mut map, byte(&4)));
        assert!(!tefstd_skipmap_del(&mut map, byte(&4)));
        assert!(tefstd_skipmap_get(&mut map, byte(&4)).is_null());
        tefstd_skipmap_free(&mut map);
    }
}
