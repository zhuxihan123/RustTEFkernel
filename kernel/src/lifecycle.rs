//! Borrowed SDK tables and owned paths. No callback outlives the component
//! library. Both the manifest address and its strings survive Vec relocation.
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

type Text = *const c_char;
type ModCallback = unsafe extern "C" fn(*mut Manifest) -> c_int;
type LoaderCallback = unsafe extern "C" fn(*mut LoaderEntry) -> c_int;

#[repr(C)]
pub(crate) struct Manifest {
    path: Text,
    id: Text,
    private_dir: Text,
    logs_dir: Text,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct LoaderInfo {
    pkg_id: Text,
    version_code: c_int,
    version: Text,
    api_version: c_int,
    plugin_count: c_int,
    plugins: *const Text,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct LoaderOps {
    load_mod: Option<ModCallback>,
    unload_mod: Option<ModCallback>,
    reload_mod: Option<ModCallback>,
    init_mod: Option<ModCallback>,
    multiplayer_info: Option<unsafe extern "C" fn(*mut Manifest) -> *const c_void>,
    init_ml: Option<LoaderCallback>,
    cleanup_ml: Option<LoaderCallback>,
    get_info: Option<unsafe extern "C" fn() -> *const LoaderInfo>,
}

#[repr(C)]
pub(crate) struct Entry<I, O> {
    info: *const I,
    pub(crate) ops: *const O,
    package: *mut c_void,
    private_dir: Text,
    logs_dir: Text,
}

type LoaderEntry = Entry<LoaderInfo, LoaderOps>;

pub(crate) struct Paths {
    private: CString,
    logs: CString,
}

fn path_string(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())
}

impl Paths {
    fn new(dir: &Path, id: &str) -> Result<Self, String> {
        Ok(Self {
            private: path_string(&dir.join("private").join(id))?,
            logs: path_string(&dir.join("logs").join(id))?,
        })
    }
}

impl<I, O> Entry<I, O> {
    pub(crate) fn new(
        dir: &Path,
        id: &str,
        info: *const I,
        ops: *const O,
        package: *mut c_void,
    ) -> Result<(Box<Self>, Paths), String> {
        let paths = Paths::new(dir, id)?;
        let entry = Self {
            info,
            ops,
            package,
            private_dir: paths.private.as_ptr(),
            logs_dir: paths.logs.as_ptr(),
        };
        Ok((Box::new(entry), paths))
    }
}

// SAFETY contract: info and dependency strings are borrowed from the loaded
// library's get_info table and remain live until the library closes.
pub(crate) unsafe fn check_info(
    id: &str,
    pkg: Text,
    n: c_int,
    deps: *const Text,
    plugins: &[String],
) -> Result<(), String> {
    // SAFETY: Checked for null before reading the caller's SDK string.
    if pkg.is_null() || unsafe { CStr::from_ptr(pkg) }.to_bytes() != id.as_bytes() {
        return Err(format!("package ID mismatch for {id}"));
    }
    if n < 0 || (n > 0 && deps.is_null()) {
        return Err(format!("invalid dependencies for {id}"));
    }
    for i in 0..n as usize {
        // SAFETY: get_info describes an array of n SDK string pointers.
        let name = unsafe { *deps.add(i) };
        if name.is_null() {
            return Err(format!("empty dependency in {id}"));
        }
        // SAFETY: Borrowed until get_info's component unloads.
        let name = unsafe { CStr::from_ptr(name) }.to_bytes();
        if !plugins.iter().any(|p| p.as_bytes() == name) {
            return Err(format!(
                "missing plugin {} for {id}",
                String::from_utf8_lossy(name)
            ));
        }
    }
    Ok(())
}

struct LoadedMod {
    manifest: Box<Manifest>,
    _path: CString,
    id: CString,
    _paths: Paths,
}

impl LoadedMod {
    fn new(directory: &Path, id: &str) -> Result<Self, String> {
        let paths = Paths::new(directory, id)?;
        let path = path_string(&directory.join("mod").join(id))?;
        let id = CString::new(id).map_err(|e| e.to_string())?;
        let manifest = Box::new(Manifest {
            path: path.as_ptr(),
            id: id.as_ptr(),
            private_dir: paths.private.as_ptr(),
            logs_dir: paths.logs.as_ptr(),
        });
        Ok(Self {
            manifest,
            _path: path,
            id,
            _paths: paths,
        })
    }
}

pub(crate) struct Loader {
    pub(crate) id: String,
    entry: Box<LoaderEntry>,
    _paths: Paths,
    mods: Vec<LoadedMod>,
}

impl Loader {
    /// The caller holds the SDK library and package through Loader::drop.
    /// All callbacks run serially on the original game thread.
    pub(crate) unsafe fn create(
        root: &Path,
        id: &str,
        ops: *const LoaderOps,
        package: *mut c_void,
        plugins: &[String],
    ) -> Result<Self, String> {
        // SAFETY: ml_create returns null or a static, aligned ml_ops_t.
        let ops = unsafe { ops.as_ref() }.ok_or("ml_create returned null")?;
        let get = ops.get_info.ok_or("missing ml.get_info")?;
        // SAFETY: get_info is the matching typed function in this table.
        let info = unsafe { get().as_ref() }.ok_or("null ml_info")?;
        // SAFETY: Pointers come from the same live ml_info_t.
        unsafe { check_info(id, info.pkg_id, info.plugin_count, info.plugins, plugins) }?;
        let (mut entry, paths) = Entry::new(&root.join("modloader"), id, info, ops, package)?;
        // SAFETY: The boxed entry and its paths remain live through cleanup.
        if let Some(init) = ops.init_ml
            && unsafe { init(&raw mut *entry) } != 0
        {
            return Err(format!("{id}: init_ml failed"));
        }
        Ok(Self {
            id: id.to_owned(),
            entry,
            _paths: paths,
            mods: Vec::new(),
        })
    }

    #[cfg(all(test, target_os = "android"))]
    pub(crate) fn loaded_ids(&self) -> Vec<&std::ffi::CStr> {
        self.mods.iter().map(|m| m.id.as_c_str()).collect()
    }

    fn ops(&self) -> &LoaderOps {
        // SAFETY: The validated static table belongs to the enclosing session.
        unsafe { &*self.entry.ops }
    }

    pub(crate) fn load(&mut self, dir: &Path, id: &str) -> Result<(), String> {
        let callback = self.ops().load_mod.ok_or("missing load_mod")?;
        let mut item = LoadedMod::new(dir, id)?;
        // SAFETY: This game-thread call retains the boxed manifest on success.
        let result = unsafe { callback(&raw mut *item.manifest) };
        if result != 0 {
            return Err(format!("{id}: load_mod returned {result}"));
        }
        self.mods.push(item);
        Ok(())
    }

    pub(crate) fn notify_start(&mut self) -> Result<(), String> {
        // The legacy SDK deliberately exposes two init_ml notifications, with
        // load_mod between them. Ownership was established only on the first.
        if let Some(init) = self.ops().init_ml {
            // SAFETY: Same loaded table and stable entry as in create.
            let result = unsafe { init(&raw mut *self.entry) };
            if result != 0 {
                return Err(format!("{}: second init_ml returned {result}", self.id));
            }
        }
        Ok(())
    }

    pub(crate) fn init_mods(&mut self, mut report: impl FnMut(String)) {
        let Some(init) = self.ops().init_mod else {
            return;
        };
        for item in &mut self.mods {
            // SAFETY: Each manifest is still owned by its successful load.
            let result = unsafe { init(&raw mut *item.manifest) };
            if result != 0 {
                report(format!("{:?}: init_mod returned {result}", item.id));
            }
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // SAFETY: The session drops loaders first, while entry, manifests,
        // package and code still live. cleanup_ml owns bulk disposal if present.
        unsafe {
            if let Some(cleanup) = self.ops().cleanup_ml {
                cleanup(&raw mut *self.entry);
            } else if let Some(unload) = self.ops().unload_mod {
                for item in self.mods.iter_mut().rev() {
                    unload(&raw mut *item.manifest);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
