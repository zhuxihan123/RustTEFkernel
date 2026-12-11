use super::*;
use std::cell::RefCell;
use std::ptr;

#[derive(Default)]
struct Trace {
    info: LoaderInfo,
    entries: Vec<*mut LoaderEntry>,
    loaded: Vec<*mut Manifest>,
    events: Vec<String>,
    fail: bool,
}
thread_local!(static TRACE: RefCell<Trace> = RefCell::default());

extern "C" fn info() -> *const LoaderInfo {
    TRACE.with_borrow_mut(|trace| {
        trace.info.pkg_id = c"lua".as_ptr();
        &raw const trace.info
    })
}

extern "C" fn start(entry: *mut LoaderEntry) -> i32 {
    TRACE.with_borrow_mut(|trace| {
        trace.entries.push(entry);
        trace.events.push("init_ml".to_owned());
        i32::from(trace.fail)
    })
}

unsafe extern "C" fn load(m: *mut Manifest) -> i32 {
    // SAFETY: The test Loader holds its manifest and strings for this callback.
    let id = unsafe { CStr::from_ptr((*m).id) }.to_string_lossy();
    TRACE.with_borrow_mut(|trace| {
        trace.events.push(format!("load:{id}"));
        if id == "bad" {
            return 3;
        }
        trace.loaded.push(m);
        0
    })
}

unsafe extern "C" fn init(m: *mut Manifest) -> i32 {
    // SAFETY: Same borrowed manifest as load_mod.
    let id = unsafe { CStr::from_ptr((*m).id) }.to_string_lossy();
    TRACE.with_borrow_mut(|trace| {
        trace.events.push(format!("init:{id}"));
        i32::from(!trace.loaded.contains(&m))
    })
}

extern "C" fn cleanup(entry: *mut LoaderEntry) -> i32 {
    TRACE.with_borrow_mut(|trace| {
        trace.entries.push(entry);
        trace.events.push("cleanup".to_owned());
    });
    0
}

fn ops() -> LoaderOps {
    LoaderOps {
        get_info: Some(info),
        init_ml: Some(start),
        cleanup_ml: Some(cleanup),
        load_mod: Some(load),
        init_mod: Some(init),
        ..Default::default()
    }
}

#[test]
fn failure_retry_and_original_sdk_sequence() {
    let ops = ops();
    let dir = Path::new("/test/mods/lua");
    // SAFETY: Local ops and thread-local get_info outlive the entire test.
    let create =
        || unsafe { Loader::create(Path::new("/test"), "lua", &ops, ptr::null_mut(), &[]) };
    TRACE.with_borrow_mut(|t| t.fail = true);
    assert!(create().is_err());
    TRACE.with_borrow_mut(|t| t.fail = false);
    let mut loader = create().unwrap();
    loader.load(dir, "efmod.test.town_npc").unwrap();
    assert!(loader.load(dir, "bad").is_err());
    loader.load(dir, "lzup.lua.creativemenu").unwrap();
    loader.notify_start().unwrap();
    loader.init_mods(|e| panic!("{e}"));
    drop(loader);
    TRACE.with_borrow(|t| {
        assert_eq!(
            t.events,
            [
                "init_ml",
                "init_ml",
                "load:efmod.test.town_npc",
                "load:bad",
                "load:lzup.lua.creativemenu",
                "init_ml",
                "init:efmod.test.town_npc",
                "init:lzup.lua.creativemenu",
                "cleanup"
            ]
        );
        assert_eq!(t.entries[1], t.entries[2]);
        assert_eq!(t.entries[2], t.entries[3]);
    });
}

#[test]
fn sdk_layout() {
    assert_eq!(size_of::<Manifest>(), 32);
    assert_eq!(size_of::<LoaderOps>(), 64);
    assert_eq!(size_of::<LoaderEntry>(), 40);
    assert_eq!(size_of::<LoaderInfo>(), 40);
    assert_eq!(std::mem::offset_of!(LoaderOps, init_ml), 40);
    assert_eq!(std::mem::offset_of!(LoaderEntry, package), 16);
}

#[cfg(target_os = "android")]
#[test]
#[ignore = "run in a separate test process with a trusted TEF_LUA_SAMPLE"]
fn real_loader_metadata() {
    let sample = std::env::var_os("TEF_LUA_SAMPLE").unwrap();
    let path = Path::new(&sample);
    let bytes = if path.extension().is_some_and(|e| e == "tefpkg") {
        crate::package::Package::open(path)
            .unwrap()
            .extract(1)
            .unwrap()
    } else {
        std::fs::read(path).unwrap()
    };
    let plan = crate::binding::inspect(&bytes, "ml_create", |_| None).unwrap();
    // SAFETY: This opt-in probe accepts only trusted lzup333 builds. Their
    // factory and get_info only return static tables. Never call init_ml
    // outside the game or with any unbound SDK slots.
    unsafe {
        let library = crate::memdl::open_library(&bytes).unwrap();
        crate::runtime::bind_slots(&library, c"ml_create", &plan).unwrap();
        for slot in &plan.slots {
            let storage = library.get::<*const *const c_void>(slot.name).unwrap();
            assert_eq!(
                storage.read(),
                slot.value,
                "{:?}",
                std::str::from_utf8(slot.name)
            );
        }
        let create = library
            .get::<unsafe extern "C" fn() -> *const LoaderOps>(b"ml_create")
            .unwrap();
        let ops = create().as_ref().unwrap();
        let info = ops.get_info.unwrap()().as_ref().unwrap();
        assert_eq!(CStr::from_ptr(info.pkg_id), c"lzup333.lualoader");
        assert_eq!(CStr::from_ptr(info.version), c"4.0.0.0");
        assert_eq!((info.version_code, info.api_version), (61, 1));
        println!(
            "lzup333.lualoader 4.0.0.0 (61), API 1, {} imports, {} unresolved outside game",
            plan.slots.len() + plan.missing.len(),
            plan.missing.len()
        );
    }
}
