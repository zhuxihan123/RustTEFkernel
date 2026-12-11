use std::ffi::{c_char, c_int, c_void};

use crate::enabled::{self, RECORD_CAPACITY};

type ReadRecord = unsafe extern "C" fn(*mut c_void, *mut c_char, c_int) -> bool;
type AppendId = unsafe extern "C" fn(*mut c_void, *const c_char) -> bool;

pub(crate) const ML_SUCCESS: c_int = 0;
pub(crate) const MOD_LOADED: c_int = 1;
pub(crate) const MOD_INITIALIZED: c_int = 2;
pub(crate) const MOD_ERROR: c_int = 3;

#[repr(C)]
#[derive(Default)]
pub(crate) struct Manifest {
    pub path: *const c_char,
    pub id: *const c_char,
    pub private_dir: *const c_char,
    pub logs_dir: *const c_char,
}

pub(crate) type ModCallback = unsafe extern "C" fn(*mut Manifest) -> c_int;
pub(crate) type LoaderCallback = unsafe extern "C" fn(*mut LoaderEntry) -> c_int;

#[repr(C)]
pub(crate) struct LoaderOps {
    pub load_mod: Option<ModCallback>,
    pub unload_mod: Option<ModCallback>,
    pub reload_mod: Option<ModCallback>,
    pub init_mod: Option<ModCallback>,
    multiplayer_info: Option<unsafe extern "C" fn(*mut Manifest) -> *const c_void>,
    pub init_ml: Option<LoaderCallback>,
    pub cleanup_ml: Option<LoaderCallback>,
    get_info: Option<unsafe extern "C" fn() -> *const c_void>,
}

#[repr(C)]
pub(crate) struct LoaderEntry {
    info: *const c_void,
    pub ops: *const LoaderOps,
    package: *mut c_void,
    private_dir: *const c_char,
    logs_dir: *const c_char,
}

#[repr(C)]
pub(crate) struct LoaderHandle {
    library: *mut c_void,
    pub entry: *mut LoaderEntry,
    pub index: usize,
}

#[repr(C)]
pub(crate) struct ModHandle {
    id: *const c_char,
    path: *const c_char,
    pub manifest: *mut Manifest,
    pub owner: *mut LoaderHandle,
    pub state: c_int,
    load_time: i64,
}

#[repr(C)]
pub(crate) struct EnabledIds {
    data: *mut *const c_char,
    len: usize,
    capacity: usize,
    element_size: usize,
}

#[cfg(not(test))]
impl EnabledIds {
    pub fn entries(&self) -> &[*const c_char] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: Only rusttef_enabled_ids constructs this C vector of aligned
        // char pointers. It owns every ID and cannot grow while borrowed here.
        unsafe { std::slice::from_raw_parts(self.data, self.len) }
    }
}

#[cfg(not(test))]
impl Drop for EnabledIds {
    fn drop(&mut self) {
        // SAFETY: This unique vector and its strings go back to their C allocator.
        unsafe { rusttef_release_ids(self) }
    }
}

#[cfg(not(test))]
unsafe extern "C" {
    pub fn rusttef_enter_transition() -> bool;
    pub fn rusttef_leave_transition();
    pub fn tefkernel_get_ml_count() -> usize;
    pub fn tefkernel_get_ml_by_index(index: usize) -> *mut LoaderHandle;
    pub fn tefkernel_get_mod_count() -> usize;
    pub fn tefkernel_get_mod_by_index(index: usize) -> *mut ModHandle;
    pub fn rusttef_prepare_loader(library: *mut c_void, package: *mut c_void) -> *mut LoaderHandle;
    pub fn rusttef_publish_loader(loader: *mut LoaderHandle) -> bool;
    pub fn rusttef_detach_loader(index: usize);
    pub fn rusttef_free_loader(loader: *mut LoaderHandle, initialized: bool);
    pub fn rusttef_init_mod_list() -> bool;
    pub fn rusttef_enabled_ids(loader: *mut LoaderHandle) -> EnabledIds;
    fn rusttef_release_ids(ids: *mut EnabledIds);
    pub fn rusttef_prepare_mod(loader: *mut LoaderHandle, id: *const c_char) -> *mut ModHandle;
    pub fn rusttef_publish_mod(handle: *mut ModHandle) -> bool;
    pub fn rusttef_detach_mod(index: usize);
    pub fn rusttef_free_mod(handle: *mut ModHandle);
    pub fn memdl_close(library: *mut c_void) -> c_int;
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_kernel_build_id() -> *const c_char {
    concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"), "\0")
        .as_ptr()
        .cast()
}

/// Walk the loader's existing fgets stream and count successfully stored IDs.
///
/// # Safety
/// The caller owns the context and callbacks for the entire call. A successful
/// read must write a NUL-terminated record within the supplied capacity.
/// Neither callback may retain the borrowed buffer or unwind into Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rusttef_read_enabled_mods(
    context: *mut c_void,
    read_record: Option<ReadRecord>,
    append_id: Option<AppendId>,
) -> c_int {
    let (Some(read_record), Some(append_id)) = (read_record, append_id) else {
        return -1;
    };
    if context.is_null() {
        return -1;
    }

    let mut record = [0; RECORD_CAPACITY];
    let mut count: c_int = 0;
    loop {
        // SAFETY: The caller supplies a live context. The stack buffer is
        // writable for the stated number of bytes and borrowed only here.
        if !unsafe {
            read_record(
                context,
                record.as_mut_ptr().cast(),
                RECORD_CAPACITY as c_int,
            )
        } {
            return count;
        }

        if enabled::terminate_mod_id(&mut record) {
            // SAFETY: the ID now ends at a NUL within this stack buffer.
            // The callback copies it using the kernel's existing allocator.
            if unsafe { append_id(context, record.as_ptr().cast()) } {
                count = count.saturating_add(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn uses_the_64_bit_sdk_layout_checked_by_abi_probe() {
        assert_eq!(ML_SUCCESS, 0);
        assert_eq!((MOD_LOADED, MOD_INITIALIZED, MOD_ERROR), (1, 2, 3));
        assert_eq!(size_of::<Manifest>(), 32);
        assert_eq!(size_of::<LoaderOps>(), 64);
        assert_eq!(offset_of!(LoaderOps, load_mod), 0);
        assert_eq!(offset_of!(LoaderOps, unload_mod), 8);
        assert_eq!(offset_of!(LoaderOps, reload_mod), 16);
        assert_eq!(offset_of!(LoaderOps, init_mod), 24);
        assert_eq!(offset_of!(LoaderOps, init_ml), 40);
        assert_eq!(offset_of!(LoaderOps, cleanup_ml), 48);
        assert_eq!(size_of::<LoaderEntry>(), 40);
        assert_eq!(offset_of!(LoaderEntry, ops), 8);
        assert_eq!(size_of::<LoaderHandle>(), 24);
        assert_eq!(offset_of!(LoaderHandle, entry), 8);
        assert_eq!(offset_of!(LoaderHandle, index), 16);
        assert_eq!(size_of::<ModHandle>(), 48);
        assert_eq!(align_of::<ModHandle>(), 8);
        assert_eq!(offset_of!(ModHandle, manifest), 16);
        assert_eq!(offset_of!(ModHandle, owner), 24);
        assert_eq!(offset_of!(ModHandle, state), 32);
        assert_eq!(offset_of!(ModHandle, load_time), 40);
        assert_eq!(size_of::<EnabledIds>(), 32);
        assert_eq!(offset_of!(EnabledIds, len), 8);
        assert_eq!(offset_of!(EnabledIds, element_size), 24);
    }
}
