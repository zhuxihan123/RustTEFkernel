use super::{API, Handle, Name, c_char, null_mut};

pub(super) unsafe extern "C" fn patchlib_string_create(text: Name) -> Handle {
    if text.is_null() {
        return null_mut();
    }
    // SAFETY: The caller lends NUL-terminated UTF-8. The result belongs to
    // the managed heap, just as for IL2CPP's native string constructor.
    API.get()
        .and_then(|api| api.string_new)
        .map_or(null_mut(), |new| unsafe { new(text) })
}

pub(super) unsafe extern "C" fn patchlib_string_length(string: Handle) -> usize {
    if string.is_null() {
        return 0;
    }
    // SAFETY: The caller keeps the managed string live for this read.
    API.get()
        .and_then(|api| api.string_length)
        .map_or(0, |len| unsafe { len(string).max(0) as usize })
}

pub(super) unsafe extern "C" fn patchlib_string_empty(string: Handle) -> bool {
    // SAFETY: Same managed string lifetime as the length operation.
    unsafe { patchlib_string_length(string) == 0 }
}

pub(super) unsafe extern "C" fn patchlib_string_cstr(string: Handle) -> *mut c_char {
    let Some(chars) = API.get().and_then(|api| api.string_chars) else {
        return null_mut();
    };
    // SAFETY: The caller roots the string throughout conversion. IL2CPP lends
    // exactly len UTF-16 units. The caller must free the C-allocated UTF-8.
    unsafe {
        let len = patchlib_string_length(string);
        if len == 0 || len > (isize::MAX as usize - 1) / 3 {
            return null_mut();
        }
        let src = chars(string);
        if src.is_null() {
            return null_mut();
        }
        let units = std::slice::from_raw_parts(src, len);
        let out = libc::malloc(len * 3 + 1).cast::<u8>();
        if out.is_null() {
            return null_mut();
        }
        let mut cursor = out;
        for ch in char::decode_utf16(units.iter().copied()) {
            let mut bytes = [0u8; 4];
            let utf8 = ch
                .unwrap_or(char::REPLACEMENT_CHARACTER)
                .encode_utf8(&mut bytes);
            cursor.copy_from_nonoverlapping(utf8.as_ptr(), utf8.len());
            cursor = cursor.add(utf8.len());
        }
        cursor.write(0);
        out.cast()
    }
}
