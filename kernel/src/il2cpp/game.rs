//! Android single-player SDK. Only call these exports from an attached
//! thread. The game owns managed handles. Store persistent ones as GC roots.
use super::{collections::*, *};
use crate::arrays::*;
use std::cell::RefCell;
use std::ffi::CString;

macro_rules! exports {
    ($name:expr,$($f:ident),+ $(,)?) => {
        $(if $name==stringify!($f).as_bytes(){return Some($f as *const c_void)})+
    }
}
mod audio;
mod buffs;
mod items;
mod net;
mod recipes;
mod tiles;
mod town;
mod ui;
pub(crate) use items::forget_item;
#[cfg(all(test, target_os = "android"))]
pub(crate) use town::{check_town, summary};
#[cfg(target_os = "android")]
pub(crate) fn install() {
    if !net::install() {
        crate::android::log(5, "Cannot attach ProcessData callback");
    }
    if !ui::resolve_draws() {
        crate::android::log(5, "Missing SpriteBatch Draw or DrawString overload");
    }
    // SAFETY: These methods and all callbacks belong to the process-lifetime
    // domain. No script or session pointer is retained by the hook itself.
    unsafe {
        for (label, id) in [
            (
                "language",
                hooks::subscribe(
                    metadata::patchlib_type_get_method(
                        ty(c"Terraria.Localization", c"LanguageManager"),
                        c"LoadLanguage".as_ptr(),
                    ),
                    None,
                    Some(translate),
                ),
            ),
            (
                "recipes",
                hooks::subscribe(
                    lookup(recipes::recipe(), c"CreateRequiredItemQuickLookups", 0),
                    Some(recipes::before_lookup),
                    None,
                ),
            ),
            (
                "textures",
                hooks::subscribe(
                    lookup(
                        ty(c"Terraria.Initializers", c"AssetInitializer"),
                        c"LoadTextures",
                        1,
                    ),
                    None,
                    Some(items::loaded),
                ),
            ),
            (
                "chat",
                hooks::subscribe(
                    lookup(ty(c"Terraria", c"NPC"), c"GetChat", 0),
                    Some(town::chat),
                    None,
                ),
            ),
            (
                "draw",
                hooks::subscribe(lookup(main_class(), c"Draw", 1), None, Some(ui::frame)),
            ),
        ] {
            if label == "draw" {
                ui::connected(id > 0)
            }
            if id < 0 {
                crate::android::log(5, &format!("Cannot attach {label} callback"))
            }
        }
    }
}
pub(crate) use town::forget_town;
pub(crate) fn reset_services() {
    items::reset();
    audio::reset();
    town::reset();
    ui::reset();
    recipes::reset();
    net::reset();
    TRANSLATORS.with_borrow_mut(Vec::clear);
}
fn element<T: Copy + Default>(arr: Handle, i: usize) -> Option<T> {
    // SAFETY: Managed array width is checked before copying into a local slot.
    unsafe {
        let mut v = T::default();
        (patchlib_array_element_size(arr) == size_of::<T>()
            && patchlib_array_at(arr, i, slot(&mut v)))
        .then_some(v)
    }
}
fn set_element<T: Copy>(arr: Handle, i: usize, mut v: T) -> bool {
    // SAFETY: Match the slot width. The SDK setter validates bounds and applies barriers.
    unsafe {
        patchlib_array_element_size(arr) == size_of::<T>()
            && patchlib_array_set(arr, i, slot(&mut v))
    }
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_main_get_cur_release,
        terraria_main_get_graphics_device,
        terraria_main_get_local_player,
        terraria_main_is_server,
        terraria_texture2d_create,
        terraria_texture2d_get_class,
        terraria_texture2d_get_width,
        terraria_texture2d_get_height,
        terraria_asset_create,
        terraria_asset_get_generic_class,
        terraria_asset_get_value,
        terraria_language_manager_create_localized_text,
        terraria_language_manager_get_localized_text,
        terraria_language_manager_register_callback,
        terraria_language_manager_unregister_callback,
        terraria_npc_id_get_count,
        terraria_buff_id_get_count,
        terraria_projectile_id_get_count,
        terraria_tile_id_get_count
    );
    audio::symbol(name)
        .or_else(|| net::symbol(name))
        .or_else(|| items::symbol(name))
        .or_else(|| tiles::symbol(name))
        .or_else(|| town::symbol(name))
        .or_else(|| ui::symbol(name))
        .or_else(|| recipes::symbol(name))
        .or_else(|| buffs::symbol(name))
}

fn main_class() -> Handle {
    ty(c"Terraria", c"Main")
}
fn main_field<T: Copy + Default>(name: &CStr) -> T {
    read(main_class(), null_mut(), name).unwrap_or_default()
}

extern "C" fn terraria_main_is_server() -> bool {
    main_field::<u8>(c"dedServ") != 0
}
extern "C" fn terraria_main_get_cur_release() -> i32 {
    main_field(c"curRelease")
}
extern "C" fn terraria_main_get_local_player() -> Handle {
    let mut h = null_mut();
    invoke(
        main_class(),
        null_mut(),
        c"get_LocalPlayer",
        &[],
        slot(&mut h),
    );
    h
}
extern "C" fn terraria_main_get_graphics_device() -> Handle {
    let mut h = null_mut();
    let game = ty(c"Microsoft.Xna.Framework", c"Game");
    invoke(
        game,
        main_field(c"instance"),
        c"get_GraphicsDevice",
        &[],
        slot(&mut h),
    );
    h
}
macro_rules! count {
    ($f:ident,$name:literal) => {
        extern "C" fn $f() -> i32 {
            vanilla_count($name).unwrap_or_default()
        }
    };
}
count!(terraria_npc_id_get_count, "NPCID");
count!(terraria_buff_id_get_count, "BuffID");
count!(terraria_projectile_id_get_count, "ProjectileID");
count!(terraria_tile_id_get_count, "TileID");

type Translate = unsafe extern "C" fn(i32) -> Name;
thread_local! {
 static TRANSLATORS:RefCell<Vec<Translate>>=const{RefCell::new(Vec::new())};
}
extern "C" fn terraria_language_manager_register_callback(cb: Option<Translate>) {
    if let Some(cb) = cb {
        TRANSLATORS.with_borrow_mut(|v| v.push(cb))
    }
}
extern "C" fn terraria_language_manager_unregister_callback(cb: Option<Translate>) -> bool {
    cb.is_some_and(|cb| {
        TRANSLATORS.with_borrow_mut(|v| remove(v, |f| std::ptr::fn_addr_eq(*f, cb)))
    })
}
fn remove<T>(v: &mut Vec<T>, predicate: impl FnMut(&T) -> bool) -> bool {
    if let Some(i) = v.iter().position(predicate) {
        v.remove(i);
        true
    } else {
        false
    }
}

fn managed(text: Name) -> Handle {
    // SAFETY: Caller lends a NUL-terminated UTF-8 string through string_new.
    unsafe { string::patchlib_string_create(text) }
}
extern "C" fn terraria_language_manager_get_localized_text(key: Name) -> Handle {
    let mut k = managed(key);
    let mut out = null_mut();
    if !k.is_null() {
        invoke(
            ty(c"Terraria.Localization", c"Language"),
            null_mut(),
            c"GetText",
            &[slot(&mut k)],
            slot(&mut out),
        );
    }
    out
}
extern "C" fn terraria_language_manager_create_localized_text(key: Name, value: Name) -> Handle {
    let mut k = managed(key);
    let mut v = managed(value);
    if k.is_null() || v.is_null() {
        return null_mut();
    }
    create(
        ty(c"Terraria.Localization", c"LocalizedText"),
        &[slot(&mut k), slot(&mut v)],
    )
}
extern "C" fn terraria_asset_get_generic_class(t: Handle) -> Handle {
    generic(ty(c"ReLogic.Content", c"Asset\x601"), &[t])
}
extern "C" fn terraria_asset_get_value(h: Handle) -> Handle {
    let cls = class(h);
    read(cls, h, c"<Value>k__BackingField")
        .or_else(|| read(cls, h, c"Value"))
        .unwrap_or_default()
}
extern "C" fn terraria_asset_create(t: Handle, v: Handle) -> Handle {
    let cls = terraria_asset_get_generic_class(t);
    let mut name = managed(c"".as_ptr());
    let h = create(cls, &[slot(&mut name)]);
    if h.is_null() || !(write(cls, h, c"<Value>k__BackingField", v) || write(cls, h, c"Value", v)) {
        return null_mut();
    }
    let mut state = 2i32;
    if invoke(cls, h, c"set_State", &[slot(&mut state)], null_mut())
        || write(cls, h, c"<State>k__BackingField", state)
        || write(cls, h, c"State", state)
    {
        h
    } else {
        null_mut()
    }
}
extern "C" fn terraria_texture2d_get_class() -> Handle {
    ty(c"Microsoft.Xna.Framework.Graphics", c"Texture2D")
}
extern "C" fn terraria_texture2d_get_width(t: Handle) -> i32 {
    read(class(t), t, c"Width").unwrap_or_default()
}
extern "C" fn terraria_texture2d_get_height(t: Handle) -> i32 {
    read(class(t), t, c"Height").unwrap_or_default()
}
unsafe extern "C" fn terraria_texture2d_create(
    mut w: i32,
    mut h: i32,
    mut fmt: i32,
    data: *const u8,
    len: usize,
) -> Handle {
    if data.is_null() || len == 0 || len > isize::MAX as usize || w <= 0 || h <= 0 {
        return null_mut();
    }
    let cls = ty(c"UnityEngine", c"Texture2D");
    let mut mip = false;
    let mut image = create(
        cls,
        &[slot(&mut w), slot(&mut h), slot(&mut fmt), slot(&mut mip)],
    );
    if image.is_null() {
        return null_mut();
    }
    let texture = ty(c"UnityEngine", c"Texture");
    invoke(
        texture,
        image,
        c"set_filterMode",
        &[slot(&mut 0i32)],
        null_mut(),
    );
    invoke(
        texture,
        image,
        c"set_wrapMode",
        &[slot(&mut 1i32)],
        null_mut(),
    );
    let mut size = 0u64;
    if !invoke(cls, image, c"GetRawImageDataSize", &[], slot(&mut size)) || size != len as u64 {
        return null_mut();
    }
    let m = lookup(cls, c"GetWritableImageData", 1);
    // SAFETY: The Android getter returns a native pixel pointer, not a boxed
    // IntPtr. Copy only the exact buffer length the game just reported.
    unsafe {
        let ptr = patchlib_method_get_pointer(m);
        if ptr.is_null() {
            return null_mut();
        }
        let get = std::mem::transmute::<Handle, unsafe extern "C" fn(Handle, i32, Handle) -> *mut u8>(
            ptr,
        );
        let dst = get(image, 0, m);
        if dst.is_null() {
            return null_mut();
        }
        std::ptr::copy(data, dst, len);
        if !invoke(cls, image, c"Apply", &[], null_mut()) {
            return null_mut();
        }
        let ctor = metadata::patchlib_type_get_method_by_param_types(
            terraria_texture2d_get_class(),
            c".ctor".as_ptr(),
            1,
            &cls,
        );
        let mut out = null_mut();
        if method::patchlib_constructor_invoke(ctor, &mut out, [slot(&mut image)].as_ptr()) {
            out
        } else {
            null_mut()
        }
    }
}
#[cfg(target_os = "android")]
unsafe extern "C" fn translate(
    instance: Handle,
    args: *mut Handle,
    _: Handle,
    _: *const method::Signature,
) {
    if instance.is_null() || args.is_null() {
        return;
    }
    // SAFETY: LoadLanguage takes a single GameCulture reference. libffi
    // lends the slot and instance on the game's language-loading thread.
    let culture = unsafe { (*args).cast::<Handle>().read() };
    let Some(id) = read::<i32>(class(culture), culture, c"LegacyId") else {
        return;
    };
    let callbacks = TRANSLATORS.with_borrow(Clone::clone);
    let mut changed = false;
    for callback in callbacks {
        // SAFETY: Registered modules keep each returned C string live until copied.
        let text = unsafe { callback(id) };
        if text.is_null() {
            continue;
        }
        let mut json = managed(text);
        if !json.is_null() {
            changed |= invoke(
                class(instance),
                instance,
                c"LoadLanguageFromFileText",
                &[slot(&mut json)],
                null_mut(),
            );
        }
    }
    if changed {
        invoke(
            class(instance),
            instance,
            c"ProcessCopyCommandsInTexts",
            &[],
            null_mut(),
        );
    }
}

#[cfg(all(test, target_os = "android"))]
pub(crate) fn check_assets() {
    let texture = terraria_texture2d_get_class();
    assert!(!texture.is_null());
    // SAFETY: Use an uninitialized XNA wrapper for field access only.
    // No Unity allocation or graphics device is requested.
    let instance = unsafe { metadata::patchlib_type_new_instance(texture) };
    assert!(!instance.is_null());
    assert!(write(texture, instance, c"Width", 32i32));
    assert!(write(texture, instance, c"Height", 16i32));
    assert_eq!(terraria_texture2d_get_width(instance), 32);
    assert_eq!(terraria_texture2d_get_height(instance), 16);
    let asset = terraria_asset_create(texture, instance);
    assert!(!asset.is_null(), "Asset<Texture2D> creation");
    assert_eq!(terraria_asset_get_value(asset), instance);
    println!("Asset<Texture2D> field round trip passed");
}
