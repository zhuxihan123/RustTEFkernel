use super::*;
#[repr(C)]
struct Buff {
    names: [Name; 3],
    id: i32,
    debuff: bool,
    flags: [bool; 4],
    early: Handle,
    init: Handle,
    apply: Option<unsafe extern "C" fn(Handle, Handle, i32)>,
}
struct Slots {
    ids: Handle,
    times: Handle,
    n: usize,
}
impl Slots {
    fn new(player: Handle) -> Option<Self> {
        if player.is_null() {
            return None;
        }
        let cls = class(player);
        let ids = read(cls, player, c"buffType")?;
        let times = read(cls, player, c"buffTime")?;
        // SAFETY: Both fields are managed arrays borrowed from the same player.
        let n = unsafe { patchlib_array_length(ids).min(patchlib_array_length(times)) };
        Some(Self { ids, times, n })
    }
    fn find(&self, id: i32) -> Option<usize> {
        (0..self.n).find(|&i| element(self.ids, i) == Some(id))
    }
    fn clear(&self, i: usize) {
        set_element(self.times, i, 0i32);
        set_element(self.ids, i, 0i32);
    }
}
fn id(h: Handle) -> Option<i32> {
    // SAFETY: SDK caller lends an aligned buff through the call. Require the live registry entry.
    let id = unsafe { h.cast::<Buff>().as_ref()?.id };
    (id > 0 && crate::content::buff(id) == h).then_some(id)
}
extern "C" fn terraria_buff_manager_add(h: Handle, p: Handle, time: i32) -> i32 {
    let (Some(id), Some(s)) = (id(h), Slots::new(p)) else {
        return -1;
    };
    if time <= 0 {
        return -1;
    }
    let old = s.find(id);
    let Some(i) = old.or_else(|| s.find(0)) else {
        return -1;
    };
    let next = time.max(old.and_then(|i| element(s.times, i)).unwrap_or(0));
    if !set_element(s.times, i, next) || !set_element(s.ids, i, id) {
        return -1;
    }
    // SAFETY: Only registered handles reach apply. The callback is invoked
    // without a registry borrow and may remove its own entry.
    unsafe {
        if let Some(apply) = (*h.cast::<Buff>()).apply {
            apply(h, p, next)
        }
    }
    next
}
extern "C" fn terraria_buff_manager_time(h: Handle, p: Handle) -> i32 {
    let (Some(id), Some(s)) = (id(h), Slots::new(p)) else {
        return 0;
    };
    s.find(id).and_then(|i| element(s.times, i)).unwrap_or(0)
}
extern "C" fn terraria_buff_manager_remove(h: Handle, p: Handle) {
    if let (Some(id), Some(s)) = (id(h), Slots::new(p))
        && let Some(i) = s.find(id)
    {
        s.clear(i)
    }
}
extern "C" fn terraria_buff_manager_clear_debuffs(p: Handle) {
    if let Some(s) = Slots::new(p) {
        for i in 0..s.n {
            let h = crate::content::buff(element(s.ids, i).unwrap_or(0));
            // SAFETY: Read the flag while the registered buff is still borrowed.
            if !h.is_null() && unsafe { (*h.cast::<Buff>()).debuff } {
                s.clear(i)
            }
        }
    }
}
type Visitor = unsafe extern "C" fn(Handle, Handle, i32);
extern "C" fn terraria_buff_manager_visit_active(p: Handle, visit: Option<Visitor>, user: Handle) {
    if let (Some(s), Some(visit)) = (Slots::new(p), visit) {
        for i in 0..s.n {
            let h = crate::content::buff(element(s.ids, i).unwrap_or(0));
            let time = element(s.times, i).unwrap_or(0);
            // SAFETY: Callback and opaque context belong to the caller for this visit.
            if !h.is_null() && time > 0 {
                unsafe { visit(user, h, time) }
            }
        }
    }
}
extern "C" fn terraria_buff_manager_refresh_display_text(h: Handle) {
    let Some(i) = id(h) else { return };
    // SAFETY: The registered handle's three identity strings are stable through unregister.
    let names = unsafe {
        (*h.cast::<Buff>())
            .names
            .map(|s| CStr::from_ptr(s).to_string_lossy().into_owned())
    };
    let lang = ty(c"Terraria", c"Lang");
    for (prefix, f) in [
        ("buff_name", c"_buffNameCache"),
        ("buff_tooltip", c"_buffDescriptionCache"),
    ] {
        let Ok(key) = CString::new(format!("{prefix}_{}_{}.{}", names[0], names[1], names[2]))
        else {
            return;
        };
        let text = terraria_language_manager_get_localized_text(key.as_ptr());
        if !text.is_null()
            && let Some(arr) = read(lang, null_mut(), f)
        {
            set_element(arr, i as usize, text);
        }
    }
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_buff_manager_add,
        terraria_buff_manager_time,
        terraria_buff_manager_remove,
        terraria_buff_manager_refresh_display_text,
        terraria_buff_manager_clear_debuffs,
        terraria_buff_manager_visit_active
    );
    None
}
