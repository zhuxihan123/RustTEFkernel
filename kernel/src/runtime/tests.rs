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
