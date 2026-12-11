use super::*;
type Add = unsafe extern "C" fn();
thread_local! {static ADD:RefCell<Vec<Add>>=const{RefCell::new(Vec::new())};}
pub(super) fn reset() {
    ADD.with_borrow_mut(Vec::clear)
}
pub(super) fn recipe() -> Handle {
    ty(c"Terraria", c"Recipe")
}
extern "C" fn terraria_recipe_manager_get_current_recipe() -> Handle {
    read(recipe(), null_mut(), c"currentRecipe").unwrap_or_default()
}
extern "C" fn terraria_recipe_set_result(mut id: i32, n: i32) {
    let h = terraria_recipe_manager_get_current_recipe();
    if h.is_null() {
        return;
    }
    let Some(item) = read::<Handle>(recipe(), h, c"createItem") else {
        return;
    };
    let mut defaults: Handle = null_mut();
    if invoke(
        class(item),
        item,
        c"SetDefaults",
        &[slot(&mut id), slot(&mut defaults)],
        null_mut(),
    ) {
        write(class(item), item, c"stack", n);
    }
}
unsafe extern "C" fn terraria_recipe_set_material(items: *const i32, n: i32) {
    let h = terraria_recipe_manager_get_current_recipe();
    if h.is_null() || items.is_null() || n <= 0 || n > i32::MAX / 2 {
        return;
    }
    let count = n as usize * 2;
    // SAFETY: SDK lends n pairs of Int32 values. Copy to a fresh managed array.
    unsafe {
        let mut pairs = patchlib_array_create(count, ty(c"System", c"Int32"));
        if patchlib_array_copy_from_c(pairs, items.cast(), count) {
            invoke(
                recipe(),
                h,
                c"SetIngredients",
                &[slot(&mut pairs)],
                null_mut(),
            );
        }
    }
}
extern "C" fn terraria_recipe_set_station(mut id: i32) {
    invoke(
        recipe(),
        terraria_recipe_manager_get_current_recipe(),
        c"SetCraftingStation",
        &[slot(&mut id)],
        null_mut(),
    );
}
extern "C" fn terraria_recipe_add() {
    invoke(recipe(), null_mut(), c"AddRecipe", &[], null_mut());
}
extern "C" fn terraria_recipe_manager_register_callback(f: Option<Add>) {
    if let Some(f) = f {
        ADD.with_borrow_mut(|v| v.push(f))
    }
}
extern "C" fn terraria_recipe_manager_unregister_callback(f: Option<Add>) -> bool {
    f.is_some_and(|f| ADD.with_borrow_mut(|v| remove(v, |p| std::ptr::fn_addr_eq(*p, f))))
}
#[cfg(target_os = "android")]
pub(super) unsafe extern "C" fn before_lookup(
    _: Handle,
    _: *mut Handle,
    _: *const method::Signature,
    _: Handle,
) -> bool {
    for callback in ADD.with_borrow(Clone::clone) {
        // SAFETY: Startup pins the registering libraries through recipe construction.
        unsafe { callback() }
    }
    false
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_recipe_set_result,
        terraria_recipe_manager_get_current_recipe,
        terraria_recipe_set_station,
        terraria_recipe_set_material,
        terraria_recipe_add,
        terraria_recipe_manager_register_callback,
        terraria_recipe_manager_unregister_callback
    );
    None
}
