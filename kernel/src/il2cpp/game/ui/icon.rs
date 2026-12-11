//! The caller owns the decoded image. Copy during registration and upload on
//! first draw, when a graphics context exists. Only the game thread uses icons.
use super::*;

#[repr(C)]
pub(super) struct Image {
    rgba: *const u8,
    size: usize,
    width: i32,
    height: i32,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(super) struct Icon {
    dimensions: [i32; 2],
    pixels: Vec<u8>,
    texture: Handle,
    root: Handle,
}

impl Icon {
    pub(super) fn bytes(&self) -> usize {
        (self.dimensions[0] * self.dimensions[1] * 4) as usize
    }

    pub(super) unsafe fn copy(raw: &Image, used: usize) -> Option<Self> {
        let (w, h) = (raw.width, raw.height);
        if raw.rgba.is_null()
            || !(1..=2048).contains(&w)
            || !(1..=2048).contains(&h)
            || raw.size != (w * h * 4) as usize
            || used.checked_add(raw.size)? > 24 * 1024 * 1024
        {
            return None;
        }
        // SAFETY: The SDK supplies tightly packed RGBA8 valid for registration.
        // Length was checked against both dimensions and the total cache limit.
        let src = unsafe { std::slice::from_raw_parts(raw.rgba, raw.size) };
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(raw.size).ok()?;
        for row in src.rchunks_exact(w as usize * 4) {
            for pixel in row.as_chunks::<4>().0 {
                let a = pixel[3] as u16;
                for channel in &pixel[..3] {
                    pixels.push(((*channel as u16 * a + 127) / 255) as u8);
                }
                pixels.push(pixel[3]);
            }
        }
        Some(Self {
            dimensions: [w, h],
            pixels,
            texture: null_mut(),
            root: null_mut(),
        })
    }

    #[cfg(target_os = "android")]
    pub(super) fn draw(&mut self, cx: f32, cy: f32) -> bool {
        let [w, h] = self.dimensions;
        if !self.pixels.is_empty() {
            let pixels = std::mem::take(&mut self.pixels);
            // SAFETY: Complete RGBA32 image, copied synchronously on the game
            // thread. Keep one GC root until removal. A failed upload is final.
            unsafe {
                self.texture = terraria_texture2d_create(w, h, 4, pixels.as_ptr(), pixels.len());
                self.root = method::patchlib_object_root(self.texture);
            }
            if self.root.is_null() {
                self.release();
            }
        }
        if self.texture.is_null() {
            return false;
        }
        let scale = 40. / w.max(h) as f32;
        let size = [w as f32 * scale, h as f32 * scale];
        image(
            self.texture,
            [cx - size[0] / 2., cy - size[1] / 2.],
            size,
            self.dimensions,
            0xffffffff,
        );
        true
    }

    // Release explicitly while the domain is live, never from TLS teardown.
    pub(super) fn release(&mut self) {
        if !self.texture.is_null() {
            invoke(
                class(self.texture),
                self.texture,
                c"Dispose",
                &[],
                null_mut(),
            );
            self.texture = null_mut();
            // SAFETY: Consume only our own token. A failed root is null.
            unsafe { method::patchlib_object_unroot(std::mem::replace(&mut self.root, null_mut())) }
        }
    }
}

#[test]
fn icon_owns_flipped_premultiplied_rgba_and_checks_bounds() {
    let mut src = [255u8, 127, 3, 128, 100, 200, 255, 0];
    let mut raw = Image {
        rgba: src.as_ptr(),
        size: 8,
        width: 1,
        height: 2,
    };
    // SAFETY: All valid reads are bounded by the live local array.
    unsafe {
        let icon = Icon::copy(&raw, 0).unwrap();
        src.fill(0);
        assert_eq!(icon.pixels, [0, 0, 0, 0, 128, 64, 2, 128]);
        assert!(Icon::copy(&raw, 24 * 1024 * 1024).is_none());
        raw.size = 7;
        assert!(Icon::copy(&raw, 0).is_none());
        raw.width = i32::MAX;
        assert!(Icon::copy(&raw, 0).is_none());
    }
}
