use super::*;
use std::path::PathBuf;
#[test]
#[ignore = "needs TEF_TEST_ROOT from build-tefkernel-android.ps1 -TestOnly"]
fn sdk_component_from_package() {
    let root = PathBuf::from(std::env::var_os("TEF_TEST_ROOT").unwrap());
    let log = root.join("modloader/logs/test.lua/events.txt");
    assert!(!log.exists(), "use a fresh fixture directory");
    let session = Session::load(&root).unwrap();
    assert_eq!(session.loaders.len(), 1);
    drop(session);
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        concat!(
            "init_ml\n",
            "load_mod efmod.test.town_npc\n",
            "load_mod lzup.lua.creativemenu\n",
            "init_ml\n",
            "init_mod efmod.test.town_npc\n",
            "init_mod lzup.lua.creativemenu\n",
            "cleanup_ml\n"
        )
    );
}

#[test]
#[ignore = "needs TEF_LUA_SAMPLE from the official release"]
fn incomplete_sdk_is_rejected_before_dlopen() {
    let sample = std::env::var_os("TEF_LUA_SAMPLE").unwrap();
    let error = Native::open(Path::new(&sample), "ml_create", &[])
        .err()
        .expect("needs game SDK");
    assert!(error.contains("missing SDK slots"), "{error}");
}

#[test]
#[ignore = "run alone on ARM64, with a trusted LuaLoader and copies of both old Mods"]
fn real_lua_mods() {
    let root = PathBuf::from(std::env::var_os("TEF_REAL_ROOT").unwrap());
    let data = CString::new(std::env::var("TEF_MANAGED").unwrap()).unwrap();
    // SAFETY: The dedicated test process uses the player's own ARM64 IL2CPP
    // image and matching metadata. Keep both resident until process exit.
    unsafe {
        let game = Box::leak(Box::new(Library::new("libil2cpp.so").unwrap()));
        let set = game
            .get::<unsafe extern "C" fn(*const libc::c_char)>(b"il2cpp_set_data_dir")
            .unwrap();
        let init = game
            .get::<unsafe extern "C" fn(*const libc::c_char) -> i32>(b"il2cpp_init")
            .unwrap();
        set(data.as_ptr());
        println!("starting IL2CPP");
        assert_ne!(init(c"rusttef-test".as_ptr()), 0);
        let lookup = |name: &std::ffi::CStr| {
            game.get::<*mut c_void>(name.to_bytes_with_nul())
                .map_or(std::ptr::null_mut(), |p| *p)
        };
        assert!(il2cpp::initialize(lookup));
        crate::arrays::initialize(lookup);
        il2cpp::live::check_reflection(game);
    }
    println!("domain ready");
    android::initialize_hooks().unwrap();
    il2cpp::install();
    println!("hooks initialized");
    let baseline = il2cpp::active_hooks();
    binding::LIVE_DOMAIN.set(true);
    let session = Session::load(&root).unwrap();
    assert_eq!(session.loaders.len(), 1);
    let (loader, native) = &session.loaders[0];
    assert_eq!(loader.id, "lzup333.lualoader");
    assert_eq!(
        loader.loaded_ids(),
        [c"efmod.test.town_npc", c"lzup.lua.creativemenu"]
    );
    let bytes = native.package.extract(1).unwrap();
    let plan = binding::inspect(&bytes, "ml_create", |_| None).unwrap();
    assert!(plan.missing.is_empty(), "{:?}", plan.missing);
    assert_eq!(plan.slots.len(), 267);
    // SAFETY: Verify each aligned import in the very same image bound
    // by Native::open. The session keeps every library live until drop.
    unsafe {
        for slot in &plan.slots {
            let storage = native
                .library
                .get::<*const *const c_void>(slot.name)
                .unwrap();
            assert_eq!(storage.read(), slot.value);
        }
    }
    println!("LuaLoader 267/267 slot addresses verified, IL2CPP active");
    let npc = content::npc_by_name(c"lzup333.lualoader", c"efmod.test.town_npc", c"town_probe");
    let base = il2cpp::vanilla_count("NPCID").unwrap();
    assert!(!npc.is_null());
    assert_eq!(content::npc(base), npc);
    println!("first custom NPC ID {base}");
    let stats = il2cpp::summary(npc);
    println!("town registration {stats:?}");
    il2cpp::check_town(npc, base);
    il2cpp::live::check_collections();
    il2cpp::check_assets();
    let loaded = il2cpp::active_hooks();
    drop(session);
    let cleaned = il2cpp::active_hooks();
    println!("active hooks (pre/post, typed) {baseline:?} -> {loaded:?} -> {cleaned:?}");
    assert_ne!(baseline, loaded);
    assert_eq!(baseline, cleaned);
    assert!(content::npc(base).is_null());
    // Exercise startup retry in the same test process. A stale callback,
    // duplicate subscription or retained Lua state must change this trace.
    let retry = Session::load(&root).unwrap();
    assert_eq!(retry.loaders.len(), 1);
    assert_eq!(
        retry.loaders[0].0.loaded_ids(),
        [c"efmod.test.town_npc", c"lzup.lua.creativemenu"]
    );
    assert_eq!(il2cpp::active_hooks(), loaded);
    let npc = content::npc(base);
    assert!(!npc.is_null());
    assert_eq!(il2cpp::summary(npc), stats);
    il2cpp::check_town(npc, base);
    drop(retry);
    assert!(content::npc(base).is_null());
    assert_eq!(il2cpp::active_hooks(), baseline);
    println!("second startup and cleanup passed");
    binding::LIVE_DOMAIN.set(false);
    assert_eq!(stats, Some((3, 3, true, true, true)));
}
