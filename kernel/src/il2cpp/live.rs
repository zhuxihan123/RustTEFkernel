//! Checks requiring an isolated ARM64 IL2CPP domain. No Unity renderer or saves.
use super::*;
use crate::arrays::*;
use collections::*;

pub(crate) fn check_collections() {
    let int = ty(c"System", c"Int32");
    let mut key = 17i32;
    let mut value = 64i32;
    let mut out = 0i32;
    let list = patchlib_list_create(2, int);
    assert!(!list.is_null(), "List<Int32> constructor");
    assert!(patchlib_list_add(list, slot(&mut value)));
    // SAFETY: The list's backing storage is Int32[], with one element added.
    unsafe {
        assert!(crate::arrays::patchlib_array_at(
            patchlib_list_get_array(list),
            0,
            slot(&mut out)
        ))
    }
    assert_eq!(out, value);
    assert!(patchlib_list_remove_at(list, 0));
    println!("List<Int32> round trip passed");
    let dict = patchlib_dictionary_create(int, int, 2);
    assert!(!dict.is_null(), "Dictionary<Int32,Int32> constructor");
    assert!(patchlib_dictionary_add(
        dict,
        slot(&mut key),
        slot(&mut value)
    ));
    assert_eq!(patchlib_dictionary_length(dict), 1);
    out = 0;
    assert!(patchlib_dictionary_get_value(
        dict,
        slot(&mut key),
        slot(&mut out)
    ));
    assert_eq!(out, value);
    assert!(patchlib_dictionary_remove(dict, slot(&mut key)));
    assert_eq!(patchlib_dictionary_length(dict), 0);
    println!("Dictionary<Int32,Int32> round trip passed");
}
pub(crate) fn check_reflection(game: &libloading::Library) {
    let int = ty(c"System", c"Int32");
    // SAFETY: The test owns this local vector. Its element is a managed
    // System.Type, the same representation produced by LuaLoader fill_type_vector.
    unsafe {
        let mut arg = metadata::patchlib_type_get_mono_type(int);
        let vector = crate::sdk::Vector {
            data: slot(&mut arg),
            size: 1,
            capacity: 1,
            elem_size: size_of::<Handle>(),
        };
        let list = patchlib_type_make_generic_type(
            ty(c"System.Collections.Generic", c"List\x601"),
            &vector,
        );
        assert!(!list.is_null());
        assert_eq!(list, class(patchlib_list_create(1, int)));
        let array = ty(c"System", c"Array");
        let def = lookup(array, c"Empty", 0);
        assert!(!def.is_null(), "missing Array.Empty<T>");
        let method = patchlib_method_make_generic_instance(def, &vector);
        assert!(!method.is_null(), "Array.Empty<int>");
        let mut result: Handle = null_mut();
        assert!(method::patchlib_method_invoke_args(
            method,
            null_mut(),
            slot(&mut result),
            std::ptr::null()
        ));
        assert!(!result.is_null());
        assert_eq!(patchlib_array_length(result), 0);
        // The legacy size query reports zero for an empty array. Verify
        // the specialization against a known managed Int32[] class.
        assert_eq!(patchlib_array_element_size(result), 0);
        assert_eq!(class(result), class(patchlib_array_create(1, int)));
        println!("SDK System.Type vector passed");
        let class_get = game
            .get::<unsafe extern "C" fn(Handle, u32) -> Handle>(b"il2cpp_array_class_get")
            .unwrap();
        let cls = class_get(int, 2);
        assert!(!cls.is_null());
        let source =
            API.get().unwrap().array_new_full.unwrap()(cls, [2usize, 2].as_mut_ptr(), null_mut());
        assert!(!source.is_null());
        assert!(patchlib_array_set(source, 3, slot(&mut 37i32)));
        let wider = patchlib_array_resize_dimension(source, 1, 3, slot(&mut -1i32));
        let larger = patchlib_array_resize_dimension(wider, 0, 3, slot(&mut -2i32));
        assert_eq!(patchlib_array_length(larger), 9);
        for (i, expected) in [0, 0, -1, 0, 37, -1, -2, -2, -2].into_iter().enumerate() {
            let mut actual = 0i32;
            assert!(patchlib_array_at(larger, i, slot(&mut actual)));
            assert_eq!(actual, expected);
        }
        println!("2D array expanded along both axes");
    }
}
