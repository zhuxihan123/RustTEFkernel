use super::*;
#[derive(Default)]
struct Items {
    prefixes: Vec<(Handle, i32)>,
    pending: Vec<(usize, usize, Handle)>,
    loaded: bool,
}
thread_local! {static STATE:RefCell<Items>=RefCell::default();}
pub(super) fn reset() {
    STATE.with_borrow_mut(|s| *s = Items::default())
}
pub(crate) fn forget_item(h: Handle) {
    STATE.with_borrow_mut(|s| s.prefixes.retain(|p| p.0 != h))
}
const SLOTS: [(&CStr, &CStr, &CStr); 9] = [
    (c"back", c"AccBack", c"Back"),
    (c"front", c"AccFront", c"Front"),
    (c"neck", c"AccNeck", c"Neck"),
    (c"face", c"AccFace", c"Face"),
    (c"handOn", c"AccHandsOn", c"HandOn"),
    (c"handOff", c"AccHandsOff", c"HandOff"),
    (c"waist", c"AccWaist", c"Waist"),
    (c"shield", c"AccShield", c"Shield"),
    (c"wing", c"Wings", c"Wing"),
];
fn index(name: Name) -> Option<usize> {
    if name.is_null() {
        return None;
    }
    // SAFETY: Loader lends a terminated slot name until return.
    let name = unsafe { CStr::from_ptr(name) };
    SLOTS.iter().position(|s| s.0 == name)
}
fn nested(cls: Handle, name: &CStr) -> Handle {
    // SAFETY: Borrowed metadata and a terminated nested type name.
    unsafe { metadata::patchlib_type_get_inner_type(cls, name.as_ptr()) }
}
fn armor(i: usize) -> Handle {
    nested(ty(c"Terraria.ID", c"ArmorIDs"), SLOTS[i].2)
}
fn grow(cls: Handle, f: &CStr, len: usize) -> Option<Handle> {
    let arr = read::<Handle>(cls, null_mut(), f)?;
    if arr.is_null() {
        return None;
    }
    // SAFETY: Caller names a one-dimensional managed array field. Publish
    // only a fully copied array and verify the field accepted the new handle.
    unsafe {
        if patchlib_array_length(arr) >= len {
            return Some(arr);
        }
        let new = patchlib_array_resize(arr, len, null_mut());
        if new.is_null() || !write(cls, null_mut(), f, new) {
            return None;
        }
        read::<Handle>(cls, null_mut(), f).filter(|&p| p == new)
    }
}
extern "C" fn terraria_item_manager_set_prefix_class(h: Handle, k: i32) {
    if !h.is_null() && (1..=7).contains(&k) {
        STATE.with_borrow_mut(|s| s.prefixes.push((h, k)))
    }
}
extern "C" fn terraria_item_manager_apply_prefix_classes() {
    let sets = nested(
        ty(c"Terraria.GameContent.Prefixes", c"PrefixLegacy"),
        c"ItemSets",
    );
    let fields = [
        c"SwordsHammersAxesPicks",
        c"SpearsMacesChainsawsDrillsPunchCannon",
        c"GunsBows",
        c"Magic",
        c"Summon",
        c"BoomerangsChakrams",
    ];
    for (h, k) in STATE.with_borrow(|s| s.prefixes.clone()) {
        let Some(i) = crate::content::item_id(h) else {
            continue;
        };
        let (cls, f) = if k == 7 {
            (
                nested(ty(c"Terraria.ID", c"ItemID"), c"Sets"),
                c"CanGetPrefixes",
            )
        } else {
            (sets, fields[k as usize - 1])
        };
        if let Some(a) = grow(cls, f, i + 1) {
            set_element(a, i, 1u8);
        }
    }
}
extern "C" fn terraria_item_manager_reserve_accessory_slot(name: Name) -> i32 {
    let Some(i) = index(name) else { return -1 };
    let cls = armor(i);
    if cls.is_null() {
        return -1;
    }
    let Some(api) = API.get() else { return -1 };
    // SAFETY: ArmorIDs metadata belongs to the initialized domain.
    let Some(n) = (unsafe { api.read_count(cls) }) else {
        return -1;
    };
    if n < 0 || n >= i16::MAX as i32 {
        return -1;
    }
    let count = field(cls, c"Count");
    // SAFETY: read_count verified the exact field and its integer representation.
    match unsafe { field::patchlib_field_get_size(count) } {
        2 => {
            write(cls, null_mut(), c"Count", (n + 1) as i16);
        }
        4 => {
            write(cls, null_mut(), c"Count", n + 1);
        }
        _ => return -1,
    }
    // SAFETY: Same metadata, no borrowed fields escape.
    if unsafe { api.read_count(cls) } != Some(n + 1) {
        return -1;
    }
    n
}
fn apply(kind: usize, i: usize, asset: Handle) -> bool {
    grow(
        ty(c"Terraria.GameContent", c"TextureAssets"),
        SLOTS[kind].1,
        i + 1,
    )
    .is_some_and(|arr| set_element(arr, i, asset))
}
extern "C" fn terraria_item_manager_set_accessory_texture(
    name: Name,
    n: i32,
    asset: Handle,
) -> bool {
    let (Some(k), Ok(i)) = (index(name), usize::try_from(n)) else {
        return false;
    };
    if asset.is_null() {
        return false;
    }
    if STATE.with_borrow(|s| s.loaded) {
        return apply(k, i, asset);
    }
    STATE.with_borrow_mut(|s| {
        if s.pending.len() >= 64 {
            return false;
        }
        s.pending.push((k, i, asset));
        true
    })
}
extern "C" fn terraria_item_manager_cancel_accessory_texture(asset: Handle) -> bool {
    if asset.is_null() {
        return false;
    }
    STATE.with_borrow_mut(|s| {
        let before = s.pending.len();
        s.pending.retain(|p| p.2 != asset);
        before != s.pending.len()
    })
}
extern "C" fn terraria_item_manager_accessory_texture_ready(name: Name, n: i32) -> bool {
    let (Some(k), Ok(i)) = (index(name), usize::try_from(n)) else {
        return false;
    };
    let cls = ty(c"Terraria.GameContent", c"TextureAssets");
    read(cls, null_mut(), SLOTS[k].1)
        .and_then(|arr| element::<Handle>(arr, i))
        .is_some_and(|h| !h.is_null())
}
extern "C" fn terraria_item_manager_set_wing_stats(
    i: i32,
    time: i32,
    speed: f32,
    acc: f32,
    hover: bool,
    hs: f32,
    ha: f32,
) -> bool {
    let Ok(i) = usize::try_from(i) else {
        return false;
    };
    let cls = nested(armor(8), c"Sets");
    let stats = [
        time as u32,
        speed.to_bits(),
        acc.to_bits(),
        hover as u32,
        hs.to_bits(),
        ha.to_bits(),
    ];
    grow(cls, c"Stats", i + 1).is_some_and(|a| set_element(a, i, stats))
}
#[cfg(target_os = "android")]
pub(super) unsafe extern "C" fn loaded(
    _: Handle,
    _: *mut Handle,
    _: Handle,
    _: *const method::Signature,
) {
    let pending = STATE.with_borrow_mut(|s| {
        s.loaded = true;
        std::mem::take(&mut s.pending)
    });
    for (k, i, h) in pending {
        if !apply(k, i, h) {
            crate::android::log(5, "Failed to apply queued accessory texture")
        }
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_item_manager_set_prefix_class,
        terraria_item_manager_apply_prefix_classes,
        terraria_item_manager_set_wing_stats,
        terraria_item_manager_accessory_texture_ready,
        terraria_item_manager_reserve_accessory_slot,
        terraria_item_manager_set_accessory_texture,
        terraria_item_manager_cancel_accessory_texture
    );
    None
}
#[test]
fn cancel_every_pending_copy_before_loader_releases_asset() {
    let a = std::ptr::dangling_mut();
    let b = std::ptr::without_provenance_mut(2);
    for (i, h) in [a, b, a].into_iter().enumerate() {
        assert!(terraria_item_manager_set_accessory_texture(
            c"wing".as_ptr(),
            i as i32,
            h
        ))
    }
    assert!(terraria_item_manager_cancel_accessory_texture(a));
    assert!(!terraria_item_manager_cancel_accessory_texture(a));
    STATE.with_borrow(|s| assert_eq!(s.pending, [(8, 1, b)]));
    assert!(terraria_item_manager_cancel_accessory_texture(b));
    reset()
}
