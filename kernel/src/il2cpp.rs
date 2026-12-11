//! Android patchlib binding. Resolve the game's C entry points once after
//! il2cpp_init. A missing entry disables only wrappers that need that entry.
//! Except for thread attach/current, Loader calls require an attached thread.
//! Metadata and managed objects are always borrowed from the game's domain.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::OnceLock;

mod collections;
mod field;
#[cfg(target_os = "android")]
mod hooks;
#[cfg(target_os = "android")]
pub(crate) use game::install;
#[cfg(all(test, target_os = "android"))]
pub(crate) use hooks::active_hooks;
#[cfg(target_os = "android")]
pub(crate) use hooks::detach_hooks;
mod game;
#[cfg(all(test, target_os = "android"))]
pub(crate) use game::{check_assets, check_town, summary};
pub(crate) use game::{forget_item, forget_town, reset_services, symbol as game_symbol};
mod metadata;
mod method;
mod string;
#[cfg(test)]
mod tests;

type Handle = *mut c_void;
type Name = *const c_char;
type ClassIter = unsafe extern "C" fn(Handle, *mut Handle) -> Handle;
static API: OnceLock<Api> = OnceLock::new();

// Keep the C prototype beside its lookup name. An unresolved function is
// represented as None, never as a callable null pointer.
macro_rules! il2cpp_api {
    ($($name:ident ($($arg:ty),*) -> $ret:ty),+ $(,)?) => {
        struct Api {
            $( $name: Option<unsafe extern "C" fn($($arg),*) -> $ret>, )+
        }

        impl Api {
            unsafe fn load(mut lookup: impl FnMut(&CStr) -> Handle) -> Self {
                Self {
                    $($name: {
                        const NAME: &CStr = match CStr::from_bytes_with_nul(
                            concat!("il2cpp_", stringify!($name), "\0").as_bytes()
                        ) {
                            Ok(name) => name,
                            Err(_) => panic!("invalid IL2CPP symbol"),
                        };
                        let address = lookup(NAME);
                        // SAFETY: initialize requires the matching loaded
                        // IL2CPP exports to outlive every SDK call.
                        (!address.is_null()).then(|| unsafe {
                            std::mem::transmute::<Handle, unsafe extern "C" fn($($arg),*) -> $ret>(address)
                        })
                    },)+
                }
            }
        }
    }
}

// TEFKernel/src/patchlib/il2cpp_api.h, Android declarations. Field flags
// and instance access use Unity's il2cpp-api-functions.h, where the object
// precedes the field, unlike the desktop TEF bridge.
il2cpp_api! {
    domain_get() -> Handle,
    domain_get_assemblies(Handle, *mut usize) -> *const Handle,
    assembly_get_image(Handle) -> Handle,
    thread_current() -> Handle,
    thread_attach(Handle) -> Handle,
    thread_detach(Handle) -> (),
    class_from_name(Handle, Name, Name) -> Handle,
    class_from_type(Handle) -> Handle,
    class_is_valuetype(Handle) -> bool,
    class_is_enum(Handle) -> bool,
    class_get_name(Handle) -> Name,
    class_get_namespace(Handle) -> Name,
    class_get_parent(Handle) -> Handle,
    class_get_type(Handle) -> Handle,
    class_get_field_from_name(Handle, Name) -> Handle,
    class_get_property_from_name(Handle, Name) -> Handle,
    class_get_method_from_name(Handle, Name, c_int) -> Handle,
    class_get_methods(Handle, *mut Handle) -> Handle,
    class_get_nested_types(Handle, *mut Handle) -> Handle,
    class_get_fields(Handle, *mut Handle) -> Handle,
    class_get_properties(Handle, *mut Handle) -> Handle,
    class_get_static_field_data(Handle) -> Handle,
    class_value_size(Handle, *mut u32) -> i32,
    runtime_class_init(Handle) -> (),
    type_get_object(Handle) -> Handle,
    type_get_type(Handle) -> c_int,
    type_is_byref(Handle) -> bool,
    array_new_full(Handle,*mut usize,*mut isize) -> Handle,
    class_get_rank(Handle) -> c_int,
    object_get_class(Handle) -> Handle,
    class_from_system_type(Handle) -> Handle,
    method_get_object(Handle, Handle) -> Handle,
    method_get_from_reflection(Handle) -> Handle,
    object_new(Handle) -> Handle,
    object_unbox(Handle) -> Handle,
    gchandle_new(Handle, bool) -> Handle,
    gchandle_free(Handle) -> (),
    field_get_flags(Handle) -> c_int,
    field_get_offset(Handle) -> usize,
    field_get_type(Handle) -> Handle,
    field_get_parent(Handle) -> Handle,
    field_get_name(Handle) -> Name,
    field_get_value(Handle, Handle, Handle) -> (),
    field_static_get_value(Handle, Handle) -> (),
    field_set_value(Handle, Handle, Handle) -> (),
    field_static_set_value(Handle, Handle) -> (),
    runtime_invoke(Handle, Handle, *mut Handle, *mut Handle) -> Handle,
    method_get_token(Handle) -> u32,
    method_get_class(Handle) -> Handle,
    method_get_return_type(Handle) -> Handle,
    method_is_generic(Handle) -> bool,
    method_is_instance(Handle) -> bool,
    method_get_name(Handle) -> Name,
    method_get_param_count(Handle) -> u32,
    method_get_param(Handle, u32) -> Handle,
    method_get_param_name(Handle, u32) -> Name,
    property_get_name(Handle) -> Name,
    property_get_get_method(Handle) -> Handle,
    property_get_set_method(Handle) -> Handle,
    string_new(Name) -> Handle,
    string_length(Handle) -> i32,
    string_chars(Handle) -> *const u16,
}

/// The resolver must return either null or the named function in the loaded
/// game. The game must keep its IL2CPP image live for the kernel's lifetime.
pub(crate) unsafe fn initialize(lookup: impl FnMut(&CStr) -> Handle) -> bool {
    // SAFETY: Called on the initializing thread after the game's original
    // initialization succeeds. Probe both borrowed handles before publishing.
    unsafe {
        let api = Api::load(lookup);
        let (Some(domain), Some(thread)) = (api.domain_get, api.thread_current) else {
            return false;
        };
        if domain().is_null() || thread().is_null() {
            return false;
        }
        API.get_or_init(|| api);
    }
    true
}

unsafe extern "C" fn patchlib_thread_attach() -> Handle {
    // SAFETY: The domain is borrowed. Only this newly attached thread may
    // detach its returned thread handle when finished.
    unsafe {
        let Some(api) = API.get() else {
            return null_mut();
        };
        let (Some(domain), Some(attach)) = (api.domain_get, api.thread_attach) else {
            return null_mut();
        };
        let domain = domain();
        if domain.is_null() {
            null_mut()
        } else {
            attach(domain)
        }
    }
}

pub(crate) fn vanilla_count(class: &str) -> Option<i32> {
    let api = API.get()?;
    let name = std::ffi::CString::new(class).ok()?;
    // SAFETY: Check thread membership before asking the live runtime for
    // metadata. Count is read only after validating its flags and width.
    unsafe {
        if api.thread_current?().is_null() {
            return None;
        }
        let ty = api.find_type(c"Terraria.ID".as_ptr(), name.as_ptr());
        if ty.is_null() {
            return None;
        }
        api.read_count(ty)
    }
}

extern "C" fn patchlib_thread_current() -> Handle {
    // SAFETY: Resolved for this process. Querying attachment needs no thread handle.
    API.get()
        .and_then(|a| a.thread_current)
        .map_or(null_mut(), |f| unsafe { f() })
}
unsafe extern "C" fn patchlib_thread_detach(thread: Handle) {
    if !thread.is_null()
        && let Some(detach) = API.get().and_then(|a| a.thread_detach)
    {
        // SAFETY: The calling Loader owns this attachment on the current thread.
        unsafe { detach(thread) }
    }
}
pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    let api = API.get()?;
    use collections::*;
    use field::*;
    use metadata::*;
    use method::*;
    use string::*;

    #[cfg(target_os = "android")]
    if let Some(f) = hooks::symbol(name) {
        return Some(f);
    }
    // Validate dependencies before the Loader can execute.
    macro_rules! wrappers {
        ($($function:ident($($dep:ident),*)),+ $(,)?) => {
            $(if name == stringify!($function).as_bytes() {
                $(api.$dep?;)*
                return Some($function as *const c_void);
            })+
        }
    }
    wrappers! {
        patchlib_thread_current(thread_current),
        patchlib_thread_detach(thread_detach),
        patchlib_array_resize_dimension(array_new_full,class_get_rank,object_get_class,runtime_invoke),
        patchlib_method_get_pointer(),
        patchlib_method_make_generic_instance(method_is_generic,method_get_object,method_get_from_reflection,method_get_class,object_get_class,runtime_invoke),
        patchlib_type_make_generic_type(class_from_system_type,class_get_type,type_get_object,object_get_class,runtime_invoke),
        patchlib_list_create(object_new,runtime_invoke,class_from_system_type),
        patchlib_list_copy_from(object_get_class,field_set_value),
        patchlib_list_get_array(object_get_class,field_get_value),
        patchlib_list_add(object_get_class,runtime_invoke),
        patchlib_list_remove(object_get_class,runtime_invoke),
        patchlib_list_remove_at(object_get_class,runtime_invoke),
        patchlib_list_clear(object_get_class,runtime_invoke),
        patchlib_dictionary_create(object_new,runtime_invoke,class_from_system_type),
        patchlib_dictionary_get_value(object_get_class,runtime_invoke),
        patchlib_dictionary_set_value(object_get_class,runtime_invoke),
        patchlib_dictionary_set_value_typed(object_get_class,runtime_invoke),
        patchlib_dictionary_add(object_get_class,runtime_invoke),
        patchlib_dictionary_remove(object_get_class,runtime_invoke),
        patchlib_dictionary_length(object_get_class,runtime_invoke),
        patchlib_dictionary_clear(object_get_class,runtime_invoke),
        patchlib_thread_attach(domain_get, thread_attach, thread_detach),
        patchlib_string_create(string_new),
        patchlib_string_length(string_length),
        patchlib_string_empty(string_length),
        patchlib_string_cstr(string_length, string_chars),
        patchlib_is_valid(),
        patchlib_type_is_same(),
        get_size_from_patch_type(),
        patchlib_type_get_type(domain_get, domain_get_assemblies, assembly_get_image, class_from_name),
        patchlib_get_basic_type(domain_get, domain_get_assemblies, assembly_get_image, class_from_name),
        patchlib_type_get_name(class_get_name),
        patchlib_type_get_namespace(class_get_namespace),
        patchlib_type_get_full_name(class_get_name, class_get_namespace),
        patchlib_type_get_parent(class_get_parent),
        patchlib_type_get_mono_type(class_get_type, type_get_object),
        patchlib_type_new_instance(object_new),
        patchlib_object_root(gchandle_new, gchandle_free),
        patchlib_object_unroot(gchandle_free),
        patchlib_type_get_field(class_get_field_from_name),
        patchlib_type_get_property(class_get_property_from_name),
        patchlib_type_get_method(class_get_methods, method_get_name),
        patchlib_type_get_method_by_param_count(class_get_method_from_name),
        patchlib_type_get_method_by_param_names(class_get_methods, method_get_name, method_get_param_count, method_get_param_name),
        patchlib_type_get_method_by_param_types(class_get_methods, method_get_name, method_get_param_count, method_get_param, class_from_type),
        patchlib_type_get_method_by_signature(class_get_methods, method_get_name, method_get_param_count, method_get_param_name, method_get_param, class_from_type),
        patchlib_type_get_inner_type(class_get_nested_types, class_get_name),
        patchlib_type_get_inner_types(class_get_nested_types, class_get_parent),
        patchlib_type_get_fields(class_get_fields, class_get_parent),
        patchlib_type_get_methods(class_get_methods, class_get_parent),
        patchlib_type_get_properties(class_get_properties, class_get_parent),
        patchlib_field_get_name(field_get_name),
        patchlib_field_set_value(field_get_flags, field_get_offset, field_get_type, type_get_type, class_from_type, class_is_valuetype, field_set_value, field_static_set_value),
        patchlib_field_get_type(field_get_type, type_get_type, class_from_type, class_is_enum, class_get_name, class_get_namespace),
        patchlib_field_is_static(field_get_flags),
        patchlib_field_is_instance(field_get_flags),
        patchlib_field_is_const(field_get_flags),
        patchlib_field_is_thread_static(field_get_offset),
        patchlib_field_get_value(field_get_flags, field_static_get_value, field_get_value),
        patchlib_field_get_pointer(field_get_flags, field_get_offset, field_get_parent, class_get_static_field_data),
        patchlib_field_get_type_handle(field_get_type, class_from_type),
        patchlib_field_get_size(field_get_type, type_get_type, class_from_type, class_value_size),
        patchlib_method_get_name(method_get_name),
        patchlib_method_get_token(method_get_token),
        patchlib_method_get_param_count(method_get_param_count),
        patchlib_method_is_instance(method_is_instance),
        patchlib_method_is_static(method_is_instance),
        patchlib_method_get_return_type(method_get_return_type, type_is_byref, type_get_type, class_from_type, class_is_enum, class_get_name, class_get_namespace),
        patchlib_method_get_signature(method_get_return_type, type_is_byref, type_get_type, class_from_type, class_is_enum, class_get_name, class_get_namespace, method_get_param_count, method_get_param, method_get_param_name, method_is_instance, method_get_token),
        patchlib_method_signature_free(),
        patchlib_method_invoke_args(runtime_invoke, method_is_instance, method_get_param_count, method_get_param, method_get_return_type, type_get_type, type_is_byref, class_from_type, class_is_valuetype, class_value_size, object_unbox),
        patchlib_constructor_invoke(method_get_class, object_new, runtime_invoke, method_is_instance, method_get_param_count, method_get_param, type_get_type, type_is_byref, class_from_type, class_is_valuetype),
        patchlib_property_get_name(property_get_name),
        patchlib_property_get_get_method(property_get_get_method),
        patchlib_property_get_set_method(property_get_set_method),
    }
    None
}

#[cfg(all(test, target_os = "android"))]
pub(crate) mod live;
