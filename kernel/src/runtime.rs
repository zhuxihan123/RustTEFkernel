//! Android startup. Dependencies are opened first and destroyed last.
//! No native code runs for an image whose SDK table cannot be bound.
mod modules;
pub(crate) mod plugins;
#[cfg(test)]
mod tests;

use std::ffi::{CString, c_void};
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::Mutex;

use crate::lifecycle::{Loader, LoaderOps};
use crate::package::Package;
use crate::{android, binding, content, enabled, il2cpp, memdl, sdk};
use libloading::Library;
use modules::Module;
use plugins::Plugin;

struct Native {
    library: ManuallyDrop<Library>,
    bias: usize,
    code: Vec<std::ops::Range<usize>>,
    factory: CString,
    package: Box<Package>,
}

impl Native {
    fn open(path: &Path, factory: &str, plugins: &[Plugin]) -> Result<Self, String> {
        let package = Package::open(path).map_err(|e| format!("open package: {e:?}"))?;
        let bytes = package
            .extract(1)
            .map_err(|e| format!("Android ARM64 entry: {e:?}"))?;
        let plan = binding::inspect(&bytes, factory, |name| {
            plugins.iter().find_map(|p| p.lookup(name))
        })?;
        if !plan.missing.is_empty() {
            let count = plan.missing.len();
            for part in plan.missing.chunks(16) {
                android::log(5, &format!("Unbound SDK: {}", part.join(", ")));
            }
            return Err(format!(
                "{count} missing SDK slots, first: {}",
                plan.missing[0]
            ));
        }
        let factory = CString::new(factory).map_err(|e| e.to_string())?;
        // SAFETY: Manager enabled this native component. Its code is trusted
        // as in the old SDK. ELF validation is an ABI check, not a sandbox.
        let library = unsafe { memdl::open_library(&bytes) }?;
        // SAFETY: The plan, code and factory name come from the same image.
        let bias = unsafe { bind_slots(&library, &factory, &plan) }?;
        Ok(Self {
            library: ManuallyDrop::new(library),
            bias,
            code: plan.code,
            factory,
            package,
        })
    }

    /// T must correspond to the factory selected when loading the image.
    unsafe fn create<T>(&self) -> Result<*const T, String> {
        // SAFETY: Our three SDK factories have no arguments and return a
        // static operations table owned by the loaded library.
        let create = unsafe {
            self.library
                .get::<unsafe extern "C" fn() -> *const T>(self.factory.as_bytes_with_nul())
        }
        .map_err(|e| e.to_string())?;
        // SAFETY: The image and bound SDK dependencies are all alive.
        Ok(unsafe { create() })
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // Startup rollback or isolated test teardown only, before any game
        // frames. Never unload a live session while callbacks are in flight.
        let belongs = |address: usize| {
            address
                .checked_sub(self.bias)
                .is_some_and(|offset| self.code.iter().any(|range| range.contains(&offset)))
        };
        if il2cpp::detach_hooks(belongs) {
            // SAFETY: This owner has finished component cleanup and removed
            // its remaining hooks. Drop this library exactly once.
            unsafe { ManuallyDrop::drop(&mut self.library) };
        } else {
            android::log(6, "Cannot detach component hooks, keeping image mapped");
        }
    }
}

/// Only call for an image matching the plan, before its factory executes.
/// Production requires complete binding. The isolated metadata test also
/// checks the subset that can run without an IL2CPP domain.
pub(crate) unsafe fn bind_slots(
    library: &Library,
    factory: &std::ffi::CStr,
    plan: &binding::Plan<'_>,
) -> Result<usize, String> {
    // SAFETY: The factory was checked to be executable. Compute the load
    // bias from its actual address and check every dlsym result against
    // the defining image. A dependency's same-name export is not a slot.
    let entry = unsafe { library.get::<*const c_void>(factory.to_bytes_with_nul()) }
        .map_err(|e| e.to_string())?;
    let bias = (*entry as usize)
        .checked_sub(plan.factory as usize)
        .ok_or("invalid ELF base")?;
    let mut writes = Vec::with_capacity(plan.slots.len());
    for slot in &plan.slots {
        // SAFETY: inspect verified an aligned pointer-sized data object.
        let dest =
            unsafe { library.get::<*mut *const c_void>(slot.name) }.map_err(|e| e.to_string())?;
        if bias.checked_add(slot.offset as usize) != Some(*dest as usize) || dest.is_null() {
            return Err("symbol belongs to a different library".into());
        }
        writes.push((*dest, slot.value));
    }
    for (dest, value) in writes {
        // SAFETY: All slots have been checked and the library has not
        // entered its SDK factory yet. Addresses live through teardown.
        unsafe {
            dest.write(value);
        }
    }
    Ok(bias)
}

// Field order keeps loaders alive through Mod cleanup, then releases module
// resources before their plugin dependencies. Only startup owns a mutable Session.
#[derive(Default)]
struct Session {
    loaders: Vec<(Loader, Native)>,
    modules: Vec<Module>,
    plugins: Vec<Plugin>,
    plugin_ids: Vec<String>,
}

impl Session {
    fn load(root: &Path) -> Result<Self, String> {
        let mut session = Self::default();
        for (kind, factory) in [
            ("plugin", "tpf_create_plugin"),
            ("module", "module_create"),
            ("modloader", "ml_create"),
        ] {
            let dir = root.join(kind);
            let ids = match enabled::list(&dir) {
                Ok(ids) => sdk::component_order(ids),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{kind}/enables.txt: {e}")),
            };
            for id in ids {
                let path = dir.join("pkg").join(format!("{id}.tefpkg"));
                let native = Native::open(&path, factory, &session.plugins)
                    .map_err(|e| format!("{id}: {e}"))?;
                match kind {
                    "plugin" => {
                        session.plugins.push(Plugin::open(native, &id)?);
                        session.plugin_ids.push(id);
                    }
                    "module" => {
                        session
                            .modules
                            .push(Module::open(native, root, &id, &session.plugin_ids)?)
                    }
                    _ => {
                        // SAFETY: ml_create's library and package are retained
                        // after Loader in the pair, including on startup failure.
                        let loader = unsafe {
                            Loader::create(
                                root,
                                &id,
                                native.create::<LoaderOps>()?,
                                native.package.as_handle(),
                                &session.plugin_ids,
                            )?
                        };
                        session.loaders.push((loader, native));
                    }
                }
            }
        }
        for (loader, _) in &mut session.loaders {
            let dir = root.join("mods").join(&loader.id);
            for id in enabled::mods(&dir).map_err(|e| format!("{}: {e}", loader.id))? {
                if let Err(error) = loader.load(&dir, &id) {
                    android::log(5, &error);
                }
            }
        }
        for module in &mut session.modules {
            module.start()?;
        }
        for (loader, _) in &mut session.loaders {
            loader.notify_start()?;
        }
        for (loader, _) in &mut session.loaders {
            loader.init_mods(|error| android::log(5, &error));
        }
        content::assign_ids(il2cpp::vanilla_count)?;
        Ok(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        while self.loaders.pop().is_some() {}
        while self.modules.pop().is_some() {}
        content::reset();
        while self.plugins.pop().is_some() {}
    }
}

// The game has no verified quiescent unload callback yet. A successful
// session stays pinned for process lifetime. Failures unwind on the creator
// thread. No thread may take this value or call the SDK through this slot.
struct Resident {
    _session: Session,
}
// SAFETY: The private slot is write-once. The only shared operation is testing
// occupancy under the startup lock. No native handle is accessed off-thread.
unsafe impl Send for Resident {}
static INSTANCE: Mutex<Option<Resident>> = Mutex::new(None);

pub(crate) fn start(root: &Path) -> Result<(), String> {
    let mut slot = INSTANCE
        .try_lock()
        .map_err(|_| "recursive kernel startup")?;
    if slot.is_some() {
        return Err("kernel already running".into());
    }
    let session = Session::load(root)?;
    *slot = Some(Resident { _session: session });
    Ok(())
}
