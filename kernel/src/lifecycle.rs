use std::ffi::{c_int, c_void};
use std::marker::PhantomData;
use std::ptr::{self, NonNull};

use crate::ffi::{self, LoaderHandle, LoaderOps, ML_SUCCESS, Manifest, ModHandle};

struct Transition(PhantomData<*mut ()>);

impl Drop for Transition {
    fn drop(&mut self) {
        // SAFETY: Only a successful enter constructs a non-Send guard. It
        // releases the platform lock on the same thread, including early exits.
        unsafe { ffi::rusttef_leave_transition() }
    }
}

impl Transition {
    fn enter() -> Option<Self> {
        // SAFETY: The platform lock is static. Nested calls on this thread fail
        // without acquiring it. Other threads wait until all callbacks return.
        unsafe { ffi::rusttef_enter_transition() }.then(|| Self(PhantomData))
    }

    fn loaders(&self) -> impl DoubleEndedIterator<Item = (usize, *mut LoaderHandle)> + '_ {
        // SAFETY: Only the lifecycle owner mutates this C list. Removal during
        // a reverse walk preserves all lower indices. C owns the backing array.
        let count = unsafe { ffi::tefkernel_get_ml_count() };
        (0..count).filter_map(|index| {
            // SAFETY: The accessor checks bounds and returns a live C handle or null.
            let loader = unsafe { ffi::tefkernel_get_ml_by_index(index) };
            (!loader.is_null()).then_some((index, loader))
        })
    }

    fn remove_mods(&self, owner: *mut LoaderHandle, notify: bool) -> c_int {
        let mut removed: c_int = 0;
        // SAFETY: The guard excludes other writers and recursive cleanup. The
        // Loader library, aligned C handle and its manifest live through unload.
        // The vector is non-owning after erase. Only C frees the removed entry.
        unsafe {
            for index in (0..ffi::tefkernel_get_mod_count()).rev() {
                let handle = ffi::tefkernel_get_mod_by_index(index);
                if handle.is_null() || (!owner.is_null() && (*handle).owner != owner) {
                    continue;
                }
                if notify && (*handle).state != 0 {
                    unload(handle);
                }
                ffi::rusttef_detach_mod(index);
                ffi::rusttef_free_mod(handle);
                removed = removed.saturating_add(1);
            }
        }
        removed
    }
}

unsafe fn operations(loader: *mut LoaderHandle, _guard: &Transition) -> &LoaderOps {
    // SAFETY: Preparation accepts only SDK entries with static callback tables.
    // Callers finish this borrow before closing the owning library.
    unsafe { &*(*(*loader).entry).ops }
}

unsafe fn unload(handle: *mut ModHandle) {
    // SAFETY: A pending or registered Mod borrows a live Loader on the current
    // lifecycle thread. This callback only borrows the C-owned manifest.
    unsafe {
        let entry = (*(*handle).owner).entry;
        if let Some(callback) = (*(*entry).ops).unload_mod {
            callback((*handle).manifest);
        }
    }
}

struct PendingMod(NonNull<ModHandle>);

impl Drop for PendingMod {
    fn drop(&mut self) {
        let handle = self.0.as_ptr();
        // SAFETY: Preparation gave us the only owning pointer. If load succeeded
        // but publication failed, undo the callback before C releases its data.
        unsafe {
            if (*handle).state == ffi::MOD_LOADED {
                unload(handle);
            }
            ffi::rusttef_free_mod(handle);
        }
    }
}

/// # Safety
/// The runtime transfers one open library and lends its package until cleanup.
/// SDK callbacks run synchronously on the calling thread and must not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rusttef_load_loader(
    library: *mut c_void,
    package: *mut c_void,
) -> *mut LoaderHandle {
    if library.is_null() {
        return ptr::null_mut();
    }
    let Some(guard) = Transition::enter() else {
        // SAFETY: A recursive request still transfers a fresh, unregistered library.
        unsafe { ffi::memdl_close(library) };
        return ptr::null_mut();
    };
    // SAFETY: C consumes the library even on failure. Publication makes the
    // handle visible during init_ml as in the old SDK. Failed setup returns it
    // to C exactly once, after withdrawing its index and before any Mod loads.
    unsafe {
        let loader = ffi::rusttef_prepare_loader(library, package);
        if loader.is_null() {
            return ptr::null_mut();
        }
        if ffi::rusttef_publish_loader(loader) {
            let init = operations(loader, &guard).init_ml;
            if init.is_none_or(|callback| callback((*loader).entry) == ML_SUCCESS) {
                return loader;
            }
            ffi::rusttef_detach_loader((*loader).index);
        }
        ffi::rusttef_free_loader(loader, false);
    }
    ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_start_loaders() {
    let Some(guard) = Transition::enter() else {
        return;
    };
    for (_, loader) in guard.loaders() {
        // SAFETY: The second SDK notification borrows the same entry on the
        // startup thread. No ownership or new library registration is involved.
        unsafe {
            if let Some(init) = operations(loader, &guard).init_ml {
                init((*loader).entry);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_reload_loaders() {
    let Some(guard) = Transition::enter() else {
        return;
    };
    for (_, loader) in guard.loaders() {
        // SAFETY: As in runtime.c, reload borrows an empty stack manifest on
        // the watcher or manual reload thread. Cleanup waits for this guard.
        unsafe {
            if let Some(reload) = operations(loader, &guard).reload_mod {
                reload(&mut Manifest::default());
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_load_mods() -> c_int {
    let Some(guard) = Transition::enter() else {
        return 0;
    };
    // SAFETY: The global C vector is initialized under the only writer guard.
    if !unsafe { ffi::rusttef_init_mod_list() } {
        return 0;
    }
    guard.remove_mods(ptr::null_mut(), true);
    let mut loaded: c_int = 0;
    for (_, loader) in guard.loaders() {
        // SAFETY: The current Loader owns the SDK callbacks for the whole batch.
        let Some(load) = (unsafe { operations(loader, &guard) }).load_mod else {
            continue;
        };
        // SAFETY: C builds a dedicated list from this Loader's package ID.
        let ids = unsafe { ffi::rusttef_enabled_ids(loader) };
        for &id in ids.entries() {
            // SAFETY: C copies the live NUL-terminated ID and reserves a slot
            // before invoking user code. The new handle is uniquely owned until
            // a successful push transfers it to the global C list.
            unsafe {
                let Some(handle) = NonNull::new(ffi::rusttef_prepare_mod(loader, id)) else {
                    continue;
                };
                let pending = PendingMod(handle);
                if load((*handle.as_ptr()).manifest) != ML_SUCCESS {
                    continue;
                }
                (*handle.as_ptr()).state = ffi::MOD_LOADED;
                if ffi::rusttef_publish_mod(handle.as_ptr()) {
                    std::mem::forget(pending);
                    loaded = loaded.saturating_add(1);
                }
            }
        }
    }
    loaded
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_init_mods() -> c_int {
    let Some(guard) = Transition::enter() else {
        return 0;
    };
    let mut initialized: c_int = 0;
    // SAFETY: Registered C handles keep their Loader and manifest through this
    // synchronous callback. No Rust reference to a mutable handle spans it.
    unsafe {
        for index in 0..ffi::tefkernel_get_mod_count() {
            let handle = ffi::tefkernel_get_mod_by_index(index);
            if handle.is_null() || (*handle).state != ffi::MOD_LOADED {
                continue;
            }
            let init = operations((*handle).owner, &guard).init_mod;
            if init.is_none_or(|callback| callback((*handle).manifest) == ML_SUCCESS) {
                (*handle).state = ffi::MOD_INITIALIZED;
                initialized = initialized.saturating_add(1);
            } else {
                (*handle).state = ffi::MOD_ERROR;
            }
        }
    }
    initialized
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_cleanup_mods() -> c_int {
    Transition::enter().map_or(0, |guard| guard.remove_mods(ptr::null_mut(), true))
}

#[unsafe(no_mangle)]
pub extern "C" fn rusttef_cleanup_loaders(owner: *mut LoaderHandle) {
    let Some(guard) = Transition::enter() else {
        return;
    };
    for (index, loader) in guard.loaders().rev() {
        if !owner.is_null() && loader != owner {
            continue;
        }
        // SAFETY: Only a live registry entry is dereferenced. The original
        // cleanup_ml owns bulk shutdown (including Lua's global callbacks).
        // Retire the Mod handles before unmapping the library and its SDK table.
        unsafe {
            ffi::rusttef_detach_loader(index);
            let cleanup = operations(loader, &guard).cleanup_ml;
            if let Some(callback) = cleanup {
                callback((*loader).entry);
            }
            guard.remove_mods(loader, cleanup.is_none());
            ffi::rusttef_free_loader(loader, true);
        }
        if !owner.is_null() {
            break;
        }
    }
}
