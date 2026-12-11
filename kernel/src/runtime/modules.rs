use std::ffi::{c_char, c_int};

use super::Native;
use crate::lifecycle::{Entry, Paths, check_info};

type Text = *const c_char;
type ModuleEntry = Entry<Info, Ops>;

#[repr(C)]
struct Info {
    id: Text,
    name: Text,
    author: Text,
    version: Text,
    version_code: c_int,
    api_version: c_int,
    plugin_count: c_int,
    plugins: *const Text,
}

#[repr(C)]
struct Ops {
    init: Option<unsafe extern "C" fn(*mut ModuleEntry) -> bool>,
    cleanup: Option<unsafe extern "C" fn(*mut ModuleEntry) -> bool>,
    hot_reload: Option<unsafe extern "C" fn(*mut ModuleEntry)>,
    info: Option<unsafe extern "C" fn() -> *const Info>,
}

pub(super) struct Module {
    entry: Box<ModuleEntry>,
    _paths: Paths,
    _native: Native,
    started: bool,
}

impl Module {
    pub(super) fn open(
        native: Native,
        root: &std::path::Path,
        id: &str,
        plugins: &[String],
    ) -> Result<Self, String> {
        // SAFETY: module_create returns the SDK's static module_ops_t.
        // Its library, package and all referenced metadata live until drop.
        let ops = unsafe { native.create::<Ops>()?.as_ref() }.ok_or("null module table")?;
        let get = ops.info.ok_or("missing module.get_info")?;
        // SAFETY: Static metadata and dependency strings belong to this module.
        let info = unsafe { get().as_ref() }.ok_or("null module info")?;
        // SAFETY: The caller keeps the library holding info loaded.
        unsafe { check_info(id, info.id, info.plugin_count, info.plugins, plugins) }?;
        let (entry, paths) = Entry::new(
            &root.join("module"),
            id,
            info,
            ops,
            native.package.as_handle(),
        )?;
        Ok(Self {
            entry,
            _paths: paths,
            _native: native,
            started: false,
        })
    }
    pub(super) fn start(&mut self) -> Result<(), String> {
        // SAFETY: The entry is pinned in its Box on the initialization thread.
        let init = unsafe { (*self.entry.ops).init }.ok_or("missing module.init")?;
        // SAFETY: No other operation borrows the module during init.
        self.started = unsafe { init(&raw mut *self.entry) };
        if !self.started {
            return Err("module.init failed".into());
        }
        Ok(())
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: Only fully initialized modules receive cleanup. Their
        // library is still loaded and the package remains open here.
        unsafe {
            if self.started
                && let Some(cleanup) = (*self.entry.ops).cleanup
            {
                cleanup(&raw mut *self.entry);
            }
        }
    }
}
