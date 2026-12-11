//! The SDK lends handles to the kernel until unregister. Only the game thread
//! may mutate registries or borrow their read-only vector views. Registration
//! order is visible until IDs are assigned. Later additions wait for a rebuild.
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

use crate::sdk::Vector;

#[repr(C)]
struct Identity {
    loader: *const c_char,
    owner: *const c_char,
    name: *const c_char,
}

#[repr(C)]
struct Item {
    id: Identity,
    has_tooltip: u8,
    sacrifice_count: c_int,
    runtime_id: c_int,
}

#[repr(C)]
struct Entity {
    id: Identity,
    runtime_id: c_int,
}

type Handle = NonNull<Identity>;

impl Identity {
    // SAFETY contract: every SDK identity points to live immutable C strings.
    unsafe fn key(&self) -> Option<[&CStr; 3]> {
        if self.loader.is_null() || self.owner.is_null() || self.name.is_null() {
            return None;
        }
        // SAFETY: Non-null, borrowed from the Loader, never retained beyond the call.
        Some(unsafe {
            [
                CStr::from_ptr(self.loader),
                CStr::from_ptr(self.owner),
                CStr::from_ptr(self.name),
            ]
        })
    }
}

#[derive(Default)]
struct Registry {
    handles: Vec<Handle>,
    view: Vector,
    base: Option<i32>,
    assigned: usize,
}

impl Registry {
    fn index(&self, id: i32) -> Option<usize> {
        let index = usize::try_from(id.checked_sub(self.base?)?).ok()?;
        (index < self.assigned).then_some(index)
    }

    fn find(&self, key: [&CStr; 3]) -> Option<Handle> {
        // SAFETY: register rejects incomplete identities. The Loader keeps all
        // three strings stable until removal and owns the rest of each handle.
        let matches = |p: &Handle| unsafe { p.as_ref().key() };
        if self.assigned == self.handles.len() {
            let i = self
                .handles
                .binary_search_by(|p| matches(p).cmp(&Some(key)))
                .ok()?;
            return Some(self.handles[i]);
        }
        self.handles
            .iter()
            .find(|p| matches(p) == Some(key))
            .copied()
    }

    fn refresh_view(&mut self) {
        self.view = Vector {
            data: self.handles.as_mut_ptr().cast(),
            size: self.handles.len(),
            capacity: self.handles.capacity(),
            elem_size: size_of::<Handle>(),
        };
    }

    fn fits(len: usize, base: i32) -> bool {
        base >= 0 && len <= (i32::MAX - base) as usize + 1
    }

    fn assign(&mut self, kind: usize, base: i32) {
        debug_assert!(Self::fits(self.handles.len(), base));
        // SAFETY: Each aligned handle is borrowed through unregister. The SDK
        // reserves runtime_id for the kernel. No Loader callback runs in sort.
        unsafe {
            self.handles
                .sort_unstable_by(|a, b| a.as_ref().key().cmp(&b.as_ref().key()));
            for (i, h) in self.handles.iter().enumerate() {
                let id = base + i as i32;
                if kind == ITEM {
                    (*h.cast::<Item>().as_ptr()).runtime_id = id;
                } else {
                    (*h.cast::<Entity>().as_ptr()).runtime_id = id;
                }
            }
        }
        self.base = Some(base);
        self.assigned = self.handles.len();
    }

    fn remove(&mut self, kind: usize, index: usize) -> bool {
        if let Some(base) = self.base
            && !Self::fits(self.handles.len() - 1, base)
        {
            return false;
        }
        let removed = self.handles.remove(index);
        if kind == ITEM {
            crate::il2cpp::forget_item(removed.as_ptr().cast());
        }
        if kind == NPC {
            crate::il2cpp::forget_town(removed.as_ptr().cast());
        }
        self.refresh_view();
        if let Some(base) = self.base {
            self.assign(kind, base);
        }
        true
    }
}

const ITEM: usize = 0;
const NPC: usize = 1;
const BUFF: usize = 2;
const PROJECTILE: usize = 3;
const TILE: usize = 4;

thread_local! {
    static TABLES: RefCell<[Registry; 5]> = RefCell::default();
}

pub(crate) fn item_id(h: *mut c_void) -> Option<usize> {
    TABLES.with_borrow(|t| {
        let i = t[ITEM]
            .handles
            .iter()
            .position(|p| p.as_ptr().cast::<c_void>() == h)?;
        (i < t[ITEM].assigned).then_some(i + t[ITEM].base? as usize)
    })
}
pub(crate) fn has_npc(h: *mut c_void) -> bool {
    TABLES.with_borrow(|t| {
        t[NPC]
            .handles
            .iter()
            .any(|p| p.as_ptr().cast::<c_void>() == h)
    })
}
#[cfg(target_os = "android")]
pub(crate) fn npc(id: i32) -> *mut c_void {
    get::<NPC>(id).cast()
}
#[cfg(all(test, target_os = "android"))]
pub(crate) fn npc_by_name(loader: &CStr, owner: &CStr, name: &CStr) -> *mut c_void {
    TABLES.with_borrow(|t| {
        t[NPC]
            .find([loader, owner, name])
            .map_or(ptr::null_mut(), |p| p.as_ptr().cast())
    })
}
pub(crate) fn buff(id: i32) -> *mut c_void {
    get::<BUFF>(id).cast()
}
pub(crate) fn reset() {
    crate::il2cpp::reset_services();
    TABLES.with(|tables| *tables.borrow_mut() = Default::default());
}

pub(crate) fn assign_ids(count: impl Fn(&str) -> Option<i32>) -> Result<(), String> {
    const CLASSES: [&str; 5] = ["ItemID", "NPCID", "BuffID", "ProjectileID", "TileID"];
    let mut bases = [None; CLASSES.len()];
    for (kind, class) in CLASSES.into_iter().enumerate() {
        if TABLES.with_borrow(|t| t[kind].handles.is_empty()) {
            continue;
        }
        bases[kind] = Some(count(class).ok_or_else(|| format!("missing {class}.Count"))?);
    }
    // Resolve game metadata outside the borrow. Validate all ranges before
    // publishing any IDs back to the Loader's handles.
    TABLES.with_borrow_mut(|tables| {
        for (kind, base) in bases.into_iter().enumerate() {
            if let Some(base) = base
                && !Registry::fits(tables[kind].handles.len(), base)
            {
                return Err(format!("invalid {} range", CLASSES[kind]));
            }
        }
        for (kind, base) in bases.into_iter().enumerate() {
            if let Some(base) = base {
                tables[kind].assign(kind, base);
            }
        }
        Ok(())
    })
}

unsafe extern "C" fn register<const K: usize>(raw: *mut Identity) -> bool {
    let Some(handle) = NonNull::new(raw) else {
        return false;
    };
    // SAFETY: The typed SDK callback receives an aligned handle of kind K,
    // whose identity is the first field. The Loader retains ownership.
    let Some(key) = (unsafe { handle.as_ref().key() }) else {
        return false;
    };
    TABLES.with_borrow_mut(|t| {
        let table = &mut t[K];
        if table.find(key).is_some() || table.handles.try_reserve(1).is_err() {
            return false;
        }
        if K == TILE {
            // SAFETY: The Tile SDK initializes the kernel-owned ID here.
            unsafe { (*raw.cast::<Entity>()).runtime_id = -1 };
        }
        table.handles.push(handle);
        table.refresh_view();
        true
    })
}

extern "C" fn unregister<const K: usize>(raw: *mut Identity) -> bool {
    TABLES.with_borrow_mut(|t| {
        let table = &mut t[K];
        table
            .handles
            .iter()
            .position(|h| h.as_ptr() == raw)
            .is_some_and(|i| table.remove(K, i))
    })
}

extern "C" fn unregister_id<const K: usize>(id: i32) -> bool {
    TABLES.with_borrow_mut(|t| {
        let table = &mut t[K];
        table.index(id).is_some_and(|i| table.remove(K, i))
    })
}

extern "C" fn get<const K: usize>(id: i32) -> *mut Identity {
    TABLES.with_borrow(|t| {
        let table = &t[K];
        table
            .index(id)
            .map_or(ptr::null_mut(), |i| table.handles[i].as_ptr())
    })
}

extern "C" fn view<const K: usize>() -> *mut Vector {
    TABLES.with_borrow_mut(|t| {
        t[K].refresh_view();
        &raw mut t[K].view
    })
}

unsafe extern "C" fn find<const K: usize>(
    loader: *const c_char,
    owner: *const c_char,
    name: *const c_char,
) -> *mut Identity {
    let identity = Identity {
        loader,
        owner,
        name,
    };
    // SAFETY: Caller lends three C strings synchronously, with nulls accepted.
    let Some(key) = (unsafe { identity.key() }) else {
        return ptr::null_mut();
    };
    TABLES.with_borrow(|t| t[K].find(key).map_or(ptr::null_mut(), Handle::as_ptr))
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    // Each manager has the same operations, with the exception of tiles.
    macro_rules! manager {
        ($kind:ident, $noun:literal) => {
            if let Some(suffix) =
                name.strip_prefix(concat!("terraria_", $noun, "_manager_").as_bytes())
            {
                return Some(match std::str::from_utf8(suffix).ok()? {
                    concat!("register_", $noun) => register::<$kind> as *const c_void,
                    concat!("unregister_", $noun) => unregister::<$kind> as *const c_void,
                    concat!("unregister_", $noun, "_by_id") if $kind != TILE => {
                        unregister_id::<$kind> as *const c_void
                    }
                    concat!("get_", $noun) => get::<$kind> as *const c_void,
                    concat!("get_", $noun, "s") if $kind != TILE => view::<$kind> as *const c_void,
                    concat!("find_", $noun) => find::<$kind> as *const c_void,
                    _ => return None,
                });
            }
        };
    }
    manager!(ITEM, "item");
    manager!(NPC, "npc");
    manager!(BUFF, "buff");
    manager!(PROJECTILE, "projectile");
    manager!(TILE, "tile");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &'static CStr) -> Identity {
        Identity {
            loader: c"lua".as_ptr(),
            owner: c"test".as_ptr(),
            name: name.as_ptr(),
        }
    }

    #[test]
    fn disjoint_registries_sort_and_preserve_original_handles() {
        assert_eq!(std::mem::offset_of!(Item, runtime_id), 32);
        assert_eq!(std::mem::offset_of!(Entity, runtime_id), 24);
        let mut item = Item {
            id: id(c"A"),
            has_tooltip: 1,
            sacrifice_count: 99,
            runtime_id: -1,
        };
        let mut a = Entity {
            id: id(c"A"),
            runtime_id: -1,
        };
        let mut b = Entity {
            id: id(c"B"),
            runtime_id: -1,
        };
        let mut late = Entity {
            id: id(c"AA"),
            runtime_id: -1,
        };
        // SAFETY: All handles outlive reset and strings have static lifetime.
        unsafe {
            assert!(register::<ITEM>(&raw mut item.id));
            assert!(register::<NPC>(&raw mut b.id));
            assert!(register::<NPC>(&raw mut a.id));
            assert!(!register::<NPC>(&raw mut a.id));
            assert!(!register::<NPC>(ptr::null_mut()));
            assert!(assign_ids(|_| Some(i32::MAX)).is_err());
            assert_eq!(item.runtime_id, -1);
            assert!(get::<ITEM>(i32::MAX).is_null());
            assert!(assign_ids(|class| (class == "ItemID").then_some(6000)).is_err());
            assert_eq!(item.runtime_id, -1);
            assert_eq!(a.runtime_id, -1);
            assign_ids(|class| Some(if class == "ItemID" { 6000 } else { 700 })).unwrap();
            assert_eq!((item.runtime_id, item.sacrifice_count), (6000, 99));
            assert_eq!(get::<ITEM>(6000), &raw mut item.id);
            assert_eq!(get::<NPC>(701), &raw mut b.id);
            assert_eq!(
                find::<NPC>(a.id.loader, a.id.owner, a.id.name),
                &raw mut a.id
            );
            let list = view::<NPC>();
            assert!(register::<NPC>(&raw mut late.id));
            assert_eq!((*list).size, 3);
            assert!(get::<NPC>(702).is_null());
            assert!(unregister_id::<NPC>(700));
            assert_eq!(late.runtime_id, 700);
            assert!(unregister::<NPC>(&raw mut b.id));
            assert!(get::<NPC>(701).is_null());
            assert!(get::<NPC>(i32::MIN).is_null());
        }
        reset();
        assert!(get::<ITEM>(6000).is_null());
    }
}
