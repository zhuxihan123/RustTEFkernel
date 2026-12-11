//! Config strings and shop arrays are lent by LuaLoader during registration.
//! Snapshot them before the Loader reuses its temporary vectors.
use super::*;
use std::collections::HashMap;
#[derive(Clone, Copy)]
#[repr(C)]
struct Offer {
    item: i32,
    copper: i32,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct Attack {
    damage: i32,
    knockback: f32,
    chance: i32,
    time: i32,
    frames: i32,
}
type Allowed = unsafe extern "C" fn(Handle) -> bool;
type Head = unsafe extern "C" fn(Handle) -> Handle;
#[repr(C)]
struct Config {
    dialogue: *const Name,
    lines: usize,
    shop: *const Offer,
    offers: usize,
    allowed: Option<Allowed>,
    attack_enabled: bool,
    attack: Attack,
}
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Town {
    next: usize,
    dialogue: Vec<CString>,
    shop: Vec<Offer>,
    allowed: Option<Allowed>,
    attack: Option<Attack>,
    head: Option<Head>,
}
thread_local! {static TOWNS:RefCell<HashMap<Handle,Town>>=RefCell::default();}
pub(super) fn reset() {
    TOWNS.with_borrow_mut(HashMap::clear)
}
pub(crate) fn forget_town(npc: Handle) {
    TOWNS.with_borrow_mut(|t| t.remove(&npc));
}

unsafe extern "C" fn terraria_npc_manager_configure_town(
    npc: Handle,
    config: *const Config,
) -> bool {
    if !crate::content::has_npc(npc) || TOWNS.with_borrow(|t| t.contains_key(&npc)) {
        return false;
    }
    // SAFETY: SDK lends one aligned config with counted arrays for this call.
    // Loader owns callback code until unregister, which also drops this entry.
    unsafe {
        let Some(c) = config.as_ref() else {
            return false;
        };
        if c.offers > 40 || c.offers > 0 && c.shop.is_null() || c.lines > 0 && c.dialogue.is_null()
        {
            return false;
        }
        let mut dialogue = Vec::new();
        if dialogue.try_reserve_exact(c.lines).is_err() {
            return false;
        }
        for i in 0..c.lines {
            let line = *c.dialogue.add(i);
            if line.is_null() || *line == 0 {
                return false;
            }
            dialogue.push(CStr::from_ptr(line).to_owned())
        }
        let shop = if c.offers == 0 {
            vec![]
        } else {
            std::slice::from_raw_parts(c.shop, c.offers).to_vec()
        };
        let limit = vanilla_count("ItemID");
        if shop.iter().any(|o| {
            o.item <= 0
                || limit.is_some_and(|n| o.item >= n)
                || !(1..=100_000_000).contains(&o.copper)
        }) {
            return false;
        }
        let town = Town {
            next: 0,
            dialogue,
            shop,
            allowed: c.allowed,
            attack: c.attack_enabled.then_some(c.attack),
            head: None,
        };
        #[cfg(target_os = "android")]
        crate::android::log(
            4,
            &format!(
                "Town registered: {} lines, {} offers, eligibility={}, attack={}",
                town.dialogue.len(),
                town.shop.len(),
                town.allowed.is_some(),
                town.attack.is_some()
            ),
        );
        TOWNS.with_borrow_mut(|t| t.insert(npc, town));
        true
    }
}
extern "C" fn terraria_npc_manager_configure_town_head(npc: Handle, head: Option<Head>) -> bool {
    TOWNS.with_borrow_mut(|t| {
        let (Some(entry), Some(f)) = (t.get_mut(&npc), head) else {
            return false;
        };
        entry.head = Some(f);
        true
    })
}

#[cfg(target_os = "android")]
pub(super) unsafe extern "C" fn chat(
    npc: Handle,
    _: *mut Handle,
    _: *const method::Signature,
    out: Handle,
) -> bool {
    if out.is_null() {
        return false;
    }
    let Some(id) = read::<i32>(class(npc), npc, c"type") else {
        return false;
    };
    let handle = crate::content::npc(id);
    TOWNS.with_borrow_mut(|towns| {
        let Some(t) = towns.get_mut(&handle) else {
            return false;
        };
        let Some(line) = t.dialogue.get(t.next) else {
            return false;
        };
        let text = managed(line.as_ptr());
        if text.is_null() {
            return false;
        }
        // SAFETY: NPC.GetChat returns one managed String reference in the result slot.
        unsafe { out.cast::<Handle>().write(text) }
        t.next = (t.next + 1) % t.dialogue.len();
        true
    })
}
#[cfg(all(test, target_os = "android"))]
pub(crate) fn summary(npc: Handle) -> Option<(usize, usize, bool, bool, bool)> {
    TOWNS.with_borrow(|t| {
        t.get(&npc).map(|e| {
            (
                e.dialogue.len(),
                e.shop.len(),
                e.allowed.is_some(),
                e.attack.is_some(),
                e.head.is_some(),
            )
        })
    })
}

extern "C" fn terraria_npc_manager_spawn(mut id: i32, x: f32, y: f32) -> i32 {
    if id <= 0 || !x.is_finite() || !y.is_finite() {
        return -1;
    }
    let mut source: Handle = null_mut();
    let mut index = -1i32;
    if invoke(
        ty(c"Terraria", c"NPC"),
        null_mut(),
        c"NewNPC",
        &[
            slot(&mut source),
            slot(&mut (x as i32)),
            slot(&mut (y as i32)),
            slot(&mut id),
            slot(&mut 0i32),
            slot(&mut 0f32),
            slot(&mut 0f32),
            slot(&mut 0f32),
            slot(&mut 0f32),
            slot(&mut 255i32),
        ],
        slot(&mut index),
    ) {
        index
    } else {
        -1
    }
}
extern "C" fn terraria_npc_manager_drop_item(mut id: i32, x: f32, y: f32, mut count: i32) -> i32 {
    if id <= 0 || count <= 0 || !x.is_finite() || !y.is_finite() {
        return -1;
    }
    let mut index = -1i32;
    if invoke(
        ty(c"Terraria", c"Item"),
        null_mut(),
        c"NewItem",
        &[
            slot(&mut (x as i32)),
            slot(&mut (y as i32)),
            slot(&mut 0i32),
            slot(&mut 0i32),
            slot(&mut id),
            slot(&mut count),
            slot(&mut false),
            slot(&mut 0i32),
            slot(&mut 0i32),
        ],
        slot(&mut index),
    ) {
        index
    } else {
        -1
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_npc_manager_configure_town,
        terraria_npc_manager_configure_town_head,
        terraria_npc_manager_drop_item,
        terraria_npc_manager_spawn
    );
    None
}

#[cfg(all(test, target_os = "android"))]
pub(crate) fn check_town(npc: Handle, id: i32) {
    let allowed = TOWNS.with_borrow(|towns| {
        let t = &towns[&npc];
        assert_eq!(
            t.shop
                .iter()
                .map(|o| (o.item, o.copper))
                .collect::<Vec<_>>(),
            [(8, 50), (28, 300), (2350, 1250)]
        );
        assert_eq!(t.attack.unwrap().damage, 15);
        t.allowed.unwrap()
    });
    // SAFETY: Called on the Loader thread while the mod and callback are live.
    // An unspawned managed NPC only exercises the custom GetChat prefix.
    unsafe {
        assert!(!allowed(npc));
        let cls = ty(c"Terraria", c"NPC");
        let instance = metadata::patchlib_type_new_instance(cls);
        assert!(!instance.is_null() && write(cls, instance, c"type", id));
        for expected in ["【1/3】", "【2/3】", "【3/3】", "【1/3】"] {
            let mut result: Handle = null_mut();
            assert!(invoke(cls, instance, c"GetChat", &[], slot(&mut result)));
            let text = string::patchlib_string_cstr(result);
            assert!(!text.is_null());
            let actual = CStr::from_ptr(text).to_string_lossy().into_owned();
            libc::free(text.cast());
            println!("GetChat {actual}");
            assert!(actual.starts_with(expected));
        }
    }
}
