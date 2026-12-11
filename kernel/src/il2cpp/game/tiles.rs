//! PE TileData uses a shared tile-definition table. The offsets in Tile
//! below belong to the ARM64 public SDK descriptor, not a managed object.
//! Verified with clang record layouts against TEF-Project 147c843e.
use super::*;
#[repr(C)]
struct Tile {
    identity: [Name; 3],
    id: i32,
    other: [u8; 204],
    width: i32,
    padding: i32,
    heights: *const i32,
    rows: i32,
    style: [u8; 19],
    container: bool,
    slots: i32,
}
const _: () = {
    assert!(std::mem::offset_of!(Tile, width) == 232);
    assert!(std::mem::offset_of!(Tile, slots) == 272);
};
fn cell<T: Copy>(cls: Handle, name: &CStr, i: usize) -> Option<T> {
    let base = read::<Handle>(cls, null_mut(), name)?;
    if base.is_null() {
        return None;
    }
    // SAFETY: Caller bounds checks the world index or PE definition index.
    // These TileData fields are native pointers borrowed on the world thread.
    Some(unsafe { base.cast::<T>().add(i).read() })
}
fn origin(tile: *const Tile, x: i32, y: i32) -> Option<(i32, i32)> {
    // SAFETY: Caller lends a registered tile descriptor and optional row heights.
    let t = unsafe { tile.as_ref()? };
    let (w, h) = (
        main_field::<i32>(c"maxTilesX"),
        main_field::<i32>(c"maxTilesY"),
    );
    if !(0..w).contains(&x) || !(0..h).contains(&y) {
        return None;
    }
    let cls = ty(c"Terraria", c"TileData");
    let i = cell::<u32>(cls, c"TileLookup", y as usize * w as usize + x as usize)? as usize;
    if i >= 200000
        || cell::<u16>(cls, c"TileType", i)? as i32 != t.id
        || cell::<u16>(cls, c"TileSHeader", i)? & 32 == 0
    {
        return None;
    }
    let pad = match t.padding {
        0 => 2,
        n => n.max(0),
    };
    let width = if t.width > 0 { t.width } else { 16 };
    // SAFETY: The SDK supplies rows height entries if the optional pointer is set.
    let height = if !t.heights.is_null() && t.rows > 0 {
        unsafe { *t.heights }
    } else {
        16
    };
    let dx = (cell::<i16>(cls, c"TileFrameX", i)? as i32).checked_div(width.checked_add(pad)?)?;
    let dy = (cell::<i16>(cls, c"TileFrameY", i)? as i32).checked_div(height.checked_add(pad)?)?;
    Some((x.checked_sub(dx)?, y.checked_sub(dy)?))
}
unsafe extern "C" fn terraria_tile_manager_get_origin(
    t: *const Tile,
    x: i32,
    y: i32,
    ox: *mut i32,
    oy: *mut i32,
) {
    let (x, y) = origin(t, x, y).unwrap_or((x, y));
    // SAFETY: Each optional output is a single writable SDK int.
    unsafe {
        if !ox.is_null() {
            ox.write(x)
        }
        if !oy.is_null() {
            oy.write(y)
        }
    }
}
extern "C" fn terraria_tile_container_slot_count(t: *const Tile) -> i32 {
    // SAFETY: Caller lends an aligned public SDK tile.
    unsafe { t.as_ref() }.map_or(0, |t| {
        if (1..=40).contains(&t.slots) {
            t.slots
        } else {
            40
        }
    })
}
fn chest(t: *const Tile, x: i32, y: i32, create: bool) -> i32 {
    // SAFETY: Read the flag before any game call while the descriptor is borrowed.
    if !unsafe { t.as_ref() }.is_some_and(|t| t.container && t.id >= 0) {
        return -1;
    }
    let Some((mut x, mut y)) = origin(t, x, y) else {
        return -1;
    };
    let cls = ty(c"Terraria", c"Chest");
    let mut index = -1i32;
    if invoke(
        cls,
        null_mut(),
        c"FindChest",
        &[slot(&mut x), slot(&mut y)],
        slot(&mut index),
    ) && index < 0
        && create
    {
        invoke(
            cls,
            null_mut(),
            c"CreateChest",
            &[slot(&mut x), slot(&mut y), slot(&mut -1i32)],
            slot(&mut index),
        );
    }
    index
}
extern "C" fn terraria_tile_container_index(t: *const Tile, x: i32, y: i32) -> i32 {
    chest(t, x, y, false)
}
fn item(t: *const Tile, x: i32, y: i32, i: i32, create: bool) -> Option<Handle> {
    if !(0..terraria_tile_container_slot_count(t)).contains(&i) {
        return None;
    }
    let idx = usize::try_from(chest(t, x, y, create)).ok()?;
    let chest = element::<Handle>(main_field(c"chest"), idx)?;
    let items = read(class(chest), chest, c"item")?;
    element::<Handle>(items, i as usize).filter(|p| !p.is_null())
}
unsafe extern "C" fn terraria_tile_container_get_slot(
    t: *const Tile,
    x: i32,
    y: i32,
    i: i32,
    id: *mut i32,
    n: *mut i32,
    p: *mut i32,
) -> bool {
    let Some(h) = item(t, x, y, i, false) else {
        return false;
    };
    let cls = class(h);
    let (Some(a), Some(b), Some(c)) = (
        read::<i32>(cls, h, c"type"),
        read::<i32>(cls, h, c"stack"),
        read::<u8>(cls, h, c"prefix"),
    ) else {
        return false;
    };
    // SAFETY: Return values through non-null caller-owned int slots.
    unsafe {
        if !id.is_null() {
            id.write(a)
        }
        if !n.is_null() {
            n.write(b)
        }
        if !p.is_null() {
            p.write(c as i32)
        }
    }
    true
}
extern "C" fn terraria_tile_container_set_slot(
    t: *const Tile,
    x: i32,
    y: i32,
    i: i32,
    mut id: i32,
    n: i32,
    p: i32,
) -> bool {
    let Some(h) = item(t, x, y, i, true) else {
        return false;
    };
    let cls = class(h);
    if id <= 0 || n <= 0 {
        return invoke(cls, h, c"TurnToAir", &[slot(&mut false)], null_mut());
    }
    let Ok(prefix) = u8::try_from(p) else {
        return false;
    };
    invoke(
        cls,
        h,
        c"SetDefaults",
        &[slot(&mut id), slot(&mut null_mut::<c_void>())],
        null_mut(),
    ) && write(cls, h, c"stack", n)
        && write(cls, h, c"prefix", prefix)
}
extern "C" fn terraria_tile_container_clear(t: *const Tile, x: i32, y: i32) -> bool {
    let n = terraria_tile_container_slot_count(t);
    n > 0 && (0..n).all(|i| terraria_tile_container_set_slot(t, x, y, i, 0, 0, 0))
}
extern "C" fn terraria_tile_manager_set_merge(a: i32, b: i32, v: bool) {
    if a < 0 || b < 0 {
        return;
    }
    let table = main_field(c"tileMerge");
    for (i, j) in [(a, b), (b, a)] {
        if let Some(row) = element::<Handle>(table, i as usize) {
            set_element(row, j as usize, v as u8);
        }
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_tile_container_clear,
        terraria_tile_container_get_slot,
        terraria_tile_container_index,
        terraria_tile_container_set_slot,
        terraria_tile_container_slot_count,
        terraria_tile_manager_get_origin,
        terraria_tile_manager_set_merge
    );
    None
}
