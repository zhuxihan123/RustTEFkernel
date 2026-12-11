//! Single-player GUI. External SpriteBatch belongs to the Loader. Internal
//! draws borrow the game's batch and balance Begin/End on the draw thread.
mod icon;
use super::*;
use std::cell::Cell;
#[repr(C)]
#[derive(Default)]
struct Frame {
    w: i32,
    h: i32,
    x: f32,
    y: f32,
    down: bool,
    pressed: bool,
}
type Draw = unsafe extern "C" fn(*const Frame, Handle);
#[repr(C)]
struct Scope {
    loader: Name,
    owner: Name,
}
#[repr(C)]
struct Desc {
    scope: Scope,
    id: Name,
    name: Name,
    icon: *const icon::Image,
    show_label: bool,
}
struct Button {
    owner: [CString; 2],
    id: CString,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    label: CString,
    icon: Option<icon::Icon>,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    show_label: bool,
    enabled: bool,
    visible: bool,
    down: bool,
    pressed: bool,
    released: bool,
}
#[derive(Default)]
struct Ui {
    buttons: Vec<Button>,
    draws: std::rc::Rc<Vec<(Draw, Handle)>>,
    installed: bool,
}

impl Ui {
    fn remove_buttons(&mut self, matches: impl Fn(&Button) -> bool) -> bool {
        let old = self.buttons.len();
        self.buttons.retain_mut(|b| {
            if !matches(b) {
                return true;
            }
            if let Some(icon) = &mut b.icon {
                icon.release();
            }
            false
        });
        old != self.buttons.len()
    }
}
thread_local! {
 static CONNECTED:Cell<bool>=const{Cell::new(false)};
 static UI:RefCell<Ui>=RefCell::default();
 static BATCH:Cell<Handle>=const{Cell::new(null_mut())};
}
#[cfg(target_os = "android")]
pub(super) fn connected(v: bool) {
    CONNECTED.set(v)
}
pub(super) fn reset() {
    UI.with_borrow_mut(|u| {
        u.remove_buttons(|_| true);
        *u = Ui::default();
    });
    BATCH.set(null_mut())
}

extern "C" fn terraria_gui_add_draw(cb: Option<Draw>, user: Handle) {
    if let Some(f) = cb {
        UI.with_borrow_mut(|u| std::rc::Rc::make_mut(&mut u.draws).push((f, user)))
    }
}
extern "C" fn terraria_gui_remove_draw(cb: Option<Draw>) {
    if let Some(f) = cb {
        UI.with_borrow_mut(|u| {
            std::rc::Rc::make_mut(&mut u.draws).retain(|(p, _)| !std::ptr::fn_addr_eq(*p, f))
        })
    }
}
extern "C" fn terraria_gui_begin_external(h: Handle) {
    BATCH.set(h)
}
extern "C" fn terraria_gui_end_external() {
    BATCH.set(null_mut())
}
fn premul(color: u32) -> u32 {
    let mut c = color.to_le_bytes();
    let a = c[3] as u16;
    for p in &mut c[..3] {
        *p = (*p as u16 * a / 255) as u8
    }
    u32::from_le_bytes(c)
}
extern "C" fn terraria_gui_rect(x: f32, y: f32, w: f32, h: f32, mut color: u32) {
    let mut b = BATCH.get();
    if b.is_null() || w <= 0. || h <= 0. {
        return;
    }
    let mut rect = [x as i32, y as i32, w as i32, h as i32];
    invoke(
        ty(c"Terraria", c"Utils"),
        null_mut(),
        c"DrawInvBG",
        &[slot(&mut b), slot(&mut rect), slot(&mut color)],
        null_mut(),
    );
}
extern "C" fn terraria_gui_string_text(mut text: Handle, x: f32, y: f32, scale: f32, c: u32) {
    let mut b = BATCH.get();
    if b.is_null() || text.is_null() {
        return;
    }
    invoke(
        ty(c"Terraria", c"Utils"),
        null_mut(),
        c"DrawBorderString",
        &[
            slot(&mut b),
            slot(&mut text),
            slot(&mut [x, y]),
            slot(&mut premul(c)),
            slot(&mut scale.max(0.01)),
            slot(&mut 0f32),
            slot(&mut 0f32),
            slot(&mut -1i32),
        ],
        null_mut(),
    );
}
extern "C" fn terraria_gui_text(text: Name, x: f32, y: f32, s: f32, c: u32) {
    if !BATCH.get().is_null() {
        terraria_gui_string_text(managed(text), x, y, s, c)
    }
}
// SpriteBatch has several 9-argument overloads. Resolve the PE signatures
// once per attached thread, before the first frame. Metadata lives with IL2CPP.
thread_local! {
    static BLIT: Cell<[Handle;2]>=const{Cell::new([null_mut();2])};
}
#[cfg(target_os = "android")]
pub(super) fn resolve_draws() -> bool {
    let graphics = c"Microsoft.Xna.Framework.Graphics";
    let batch = ty(graphics, c"SpriteBatch");
    let vector = ty(c"Microsoft.Xna.Framework", c"Vector2");
    let color = ty(graphics, c"Color");
    let single = ty(c"System", c"Single");
    let fx = ty(graphics, c"SpriteEffects");
    let resolve = |name: &CStr, types: [Handle; 9], names: [&CStr; 9]| {
        let names = names.map(CStr::as_ptr);
        // SAFETY: Names and class arrays contain exactly nine entries.
        unsafe {
            metadata::patchlib_type_get_method_by_signature(
                batch,
                name.as_ptr(),
                9,
                types.as_ptr(),
                names.as_ptr(),
            )
        }
    };
    let image = resolve(
        c"Draw",
        [
            ty(graphics, c"Texture2D"),
            vector,
            ty(c"Microsoft.Xna.Framework", c"Rectangle"),
            color,
            single,
            vector,
            vector,
            fx,
            single,
        ],
        [
            c"texture",
            c"position",
            c"srcRect",
            c"color",
            c"rotation",
            c"origin",
            c"scale",
            c"effects",
            c"layerDepth",
        ],
    );
    let text = resolve(
        c"DrawString",
        [
            ty(graphics, c"SpriteFont"),
            ty(c"System", c"String"),
            vector,
            color,
            single,
            vector,
            single,
            fx,
            single,
        ],
        [
            c"spriteFont",
            c"text",
            c"position",
            c"color",
            c"rotation",
            c"origin",
            c"scale",
            c"effects",
            c"layerDepth",
        ],
    );
    // PE 301763 takes Rectangle by ref. The runtime argument adapter
    // consumes a pointer slot for that parameter, never an inline value.
    if !image.is_null() {
        let Some(api) = API.get() else { return false };
        let (Some(param), Some(byref)) = (api.method_get_param, api.type_is_byref) else {
            return false;
        };
        // SAFETY: The matched Draw method has exactly nine parameters.
        if !unsafe { byref(param(image, 2)) } {
            return false;
        }
    }
    BLIT.set([image, text]);
    !image.is_null() && !text.is_null()
}
fn draw(index: usize, args: [Handle; 9]) {
    let batch = BATCH.get();
    let m = BLIT.get()[index];
    if batch.is_null() || m.is_null() {
        return;
    }
    // SAFETY: The PE overload was resolved by exact type and name. Borrow
    // all nine argument slots only through this synchronous managed call.
    unsafe {
        method::patchlib_method_invoke_args(m, batch, null_mut(), args.as_ptr());
    }
}
extern "C" fn terraria_gui_draw_string(
    mut font: Handle,
    s: Name,
    x: f32,
    y: f32,
    mut scale: f32,
    c: u32,
) {
    if font.is_null() || BATCH.get().is_null() {
        return;
    }
    let mut text = managed(s);
    if text.is_null() {
        return;
    }
    draw(
        1,
        [
            slot(&mut font),
            slot(&mut text),
            slot(&mut [x, y]),
            slot(&mut premul(c)),
            slot(&mut 0f32),
            slot(&mut [0f32; 2]),
            slot(&mut scale),
            slot(&mut 0i32),
            slot(&mut 0f32),
        ],
    )
}
fn image(mut t: Handle, pos: [f32; 2], size: [f32; 2], src: [i32; 2], c: u32) {
    if t.is_null() || src[0] <= 0 || src[1] <= 0 || size[0] <= 0. || size[1] <= 0. {
        return;
    }
    let mut rect = [0, 0, src[0], src[1]];
    let mut scale = [size[0] / src[0] as f32, size[1] / src[1] as f32];
    let mut rect_ptr = slot(&mut rect);
    let mut pos = pos;
    draw(
        0,
        [
            slot(&mut t),
            slot(&mut pos),
            slot(&mut rect_ptr),
            slot(&mut premul(c)),
            slot(&mut 0f32),
            slot(&mut [0f32; 2]),
            slot(&mut scale),
            slot(&mut 0i32),
            slot(&mut 0f32),
        ],
    )
}
extern "C" fn terraria_gui_image(t: Handle, x: f32, y: f32, w: f32, h: f32, c: u32) {
    image(t, [x, y], [w, h], [32, 32], c)
}
extern "C" fn terraria_gui_image_raw(t: Handle, x: f32, y: f32, w: f32, h: f32, c: u32) {
    image(
        t,
        [x, y],
        [w, h],
        [
            terraria_texture2d_get_width(t),
            terraria_texture2d_get_height(t),
        ],
        c,
    )
}

fn text(p: Name) -> Option<CString> {
    // SAFETY: SDK strings are borrowed through this call only.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p).to_owned() })
}
fn owner(s: *const Scope) -> Option<[CString; 2]> {
    // SAFETY: A non-null scope points at the live SDK descriptor.
    let s = unsafe { s.as_ref()? };
    Some([text(s.loader)?, text(s.owner)?])
}
fn button(s: *const Scope, id: Name, f: impl FnOnce(&mut Button) -> bool) -> bool {
    // SAFETY: Scope and ID remain live during lookup. Queries allocate nothing.
    unsafe {
        let Some(s) = s.as_ref() else { return false };
        if s.loader.is_null() || s.owner.is_null() || id.is_null() {
            return false;
        }
        UI.with_borrow_mut(|u| {
            u.buttons
                .iter_mut()
                .find(|b| {
                    b.owner[0].as_c_str() == CStr::from_ptr(s.loader)
                        && b.owner[1].as_c_str() == CStr::from_ptr(s.owner)
                        && b.id.as_c_str() == CStr::from_ptr(id)
                })
                .is_some_and(f)
        })
    }
}
extern "C" fn terraria_button_manager_register(desc: *const Desc) -> bool {
    // SAFETY: SDK lends the button descriptor and strings while we copy them.
    let Some(d) = (unsafe { desc.as_ref() }) else {
        return false;
    };
    let (Some(owner), Some(id)) = (owner(&d.scope), text(d.id)) else {
        return false;
    };
    let Some(label) = text(d.name) else {
        return false;
    };
    if !terraria_button_manager_available()
        || !(1..=128).contains(&label.as_bytes().len())
        || !owner.iter().chain([&id]).all(|part| {
            (1..=64).contains(&part.as_bytes().len())
                && part
                    .as_bytes()
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
        })
        || button(&d.scope, d.id, |_| true)
    {
        return false;
    }
    UI.with_borrow_mut(|u| {
        if u.buttons.len() >= 256 {
            return false;
        }
        // SAFETY: The descriptor and its optional image are borrowed only
        // during this call. The stored icon owns a separate copy of the pixels.
        let icon = unsafe {
            if let Some(raw) = d.icon.as_ref() {
                let used = u
                    .buttons
                    .iter()
                    .filter_map(|b| b.icon.as_ref())
                    .map(icon::Icon::bytes)
                    .sum();
                let Some(icon) = icon::Icon::copy(raw, used) else {
                    return false;
                };
                Some(icon)
            } else {
                None
            }
        };
        u.buttons.push(Button {
            icon,
            show_label: d.show_label,
            owner,
            id,
            label,
            enabled: true,
            visible: true,
            down: false,
            pressed: false,
            released: false,
        });
        true
    })
}
extern "C" fn terraria_button_manager_unregister(s: *const Scope, id: Name) -> bool {
    let (Some(o), Some(i)) = (owner(s), text(id)) else {
        return false;
    };
    UI.with_borrow_mut(|u| u.remove_buttons(|b| b.owner == o && b.id == i))
}
extern "C" fn terraria_button_manager_unregister_owner(s: *const Scope) {
    if let Some(o) = owner(s) {
        UI.with_borrow_mut(|u| {
            u.remove_buttons(|b| b.owner == o);
        })
    }
}
macro_rules! query {
    ($f:ident,$field:ident) => {
        extern "C" fn $f(s: *const Scope, id: Name) -> bool {
            button(s, id, |b| b.$field)
        }
    };
}
query!(terraria_button_manager_down, down);
query!(terraria_button_manager_pressed, pressed);
query!(terraria_button_manager_released, released);
extern "C" fn terraria_button_manager_set_enabled(s: *const Scope, id: Name, v: bool) -> bool {
    button(s, id, |b| {
        b.enabled = v;
        true
    })
}
extern "C" fn terraria_button_manager_set_visible(s: *const Scope, id: Name, v: bool) -> bool {
    button(s, id, |b| {
        b.visible = v;
        true
    })
}
extern "C" fn terraria_button_manager_configure_storage(_dir: Name) {
    // Deprecated by the SDK. The caller cannot override kernel storage.
}
extern "C" fn terraria_button_manager_shutdown() {
    UI.with_borrow_mut(|u| {
        u.remove_buttons(|_| true);
        u.installed = false;
    })
}
extern "C" fn terraria_button_manager_install() {
    UI.with_borrow_mut(|u| u.installed = CONNECTED.get())
}
extern "C" fn terraria_button_manager_available() -> bool {
    UI.with_borrow(|u| u.installed)
}
extern "C" fn terraria_button_manager_error() -> Name {
    if terraria_button_manager_available() {
        c"".as_ptr()
    } else {
        c"Main.Draw unavailable".as_ptr()
    }
}
#[cfg(target_os = "android")]
pub(super) unsafe extern "C" fn frame(
    _: Handle,
    _: *mut Handle,
    _: Handle,
    _: *const method::Signature,
) {
    if UI.with_borrow(|u| u.buttons.is_empty() && u.draws.is_empty()) {
        return;
    }
    let batch = main_field::<Handle>(c"spriteBatch");
    if batch.is_null() {
        return;
    }
    let down = main_field::<u8>(c"mouseLeft") != 0;
    let frame = Frame {
        w: main_field(c"screenWidth"),
        h: main_field(c"screenHeight"),
        x: main_field::<i32>(c"mouseX") as f32,
        y: main_field::<i32>(c"mouseY") as f32,
        down,
        pressed: down && main_field::<u8>(c"mouseLeftRelease") != 0,
    };
    if !invoke(class(batch), batch, c"Begin", &[], null_mut()) {
        return;
    }
    BATCH.set(batch);
    let draws = UI.with_borrow_mut(|u| {
        for (i, b) in u.buttons.iter_mut().enumerate() {
            let x = frame.w as f32 - 126.;
            let y = 60. + i as f32 * 55.;
            let hit = b.enabled
                && b.visible
                && frame.down
                && (x..x + 116.).contains(&frame.x)
                && (y..y + 50.).contains(&frame.y);
            b.pressed = hit && !b.down;
            b.released = !hit && b.down;
            b.down = hit;
            if b.visible {
                terraria_gui_rect(x, y, 116., 50., if hit { 0xffaaaaaa } else { 0xddffffff });
                let center = x + if b.show_label { 25. } else { 58. };
                let shown = b
                    .icon
                    .as_mut()
                    .is_some_and(|icon| icon.draw(center, y + 25.));
                if !shown || b.show_label {
                    let left = x + if shown { 48. } else { 8. };
                    terraria_gui_text(b.label.as_ptr(), left, y + 10., 0.8, 0xffffffff);
                }
            }
        }
        u.draws.clone()
    });
    for &(f, user) in draws.iter() {
        // SAFETY: Session pins each registered callback and user pointer for this frame.
        unsafe { f(&frame, user) }
    }
    BATCH.set(null_mut());
    invoke(class(batch), batch, c"End", &[], null_mut());
}
pub(super) fn symbol(name: &[u8]) -> Option<*const c_void> {
    exports!(
        name,
        terraria_gui_add_draw,
        terraria_gui_remove_draw,
        terraria_gui_begin_external,
        terraria_gui_end_external,
        terraria_gui_text,
        terraria_gui_string_text,
        terraria_gui_draw_string,
        terraria_gui_rect,
        terraria_gui_image,
        terraria_gui_image_raw,
        terraria_button_manager_available,
        terraria_button_manager_error,
        terraria_button_manager_configure_storage,
        terraria_button_manager_install,
        terraria_button_manager_shutdown,
        terraria_button_manager_register,
        terraria_button_manager_unregister,
        terraria_button_manager_unregister_owner,
        terraria_button_manager_down,
        terraria_button_manager_pressed,
        terraria_button_manager_released,
        terraria_button_manager_set_enabled,
        terraria_button_manager_set_visible
    );
    None
}
#[test]
fn scoped_buttons_validate_registration_and_removal() {
    reset();
    let mut d = Desc {
        scope: Scope {
            loader: c"lzup333.lualoader".as_ptr(),
            owner: c"test-1".as_ptr(),
        },
        id: c"menu_01".as_ptr(),
        name: c"Menu".as_ptr(),
        icon: std::ptr::null(),
        show_label: true,
    };
    assert!(!terraria_button_manager_register(&d));
    CONNECTED.set(true);
    terraria_button_manager_install();
    assert!(terraria_button_manager_register(&d));
    assert!(!terraria_button_manager_register(&d));
    d.scope.owner = c"bad/path".as_ptr();
    assert!(!terraria_button_manager_register(&d));
    d.scope.owner = c"test-2".as_ptr();
    assert!(terraria_button_manager_register(&d));
    terraria_button_manager_unregister_owner(&d.scope);
    assert!(!terraria_button_manager_unregister(&d.scope, d.id));
    d.scope.owner = c"test-1".as_ptr();
    assert!(terraria_button_manager_unregister(&d.scope, d.id));
    terraria_button_manager_shutdown();
    CONNECTED.set(false);
}
