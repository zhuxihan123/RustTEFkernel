//! SDK contract for all entry points below. Serialize operations on writable
//! packages and borrow exclusively for mutations. Entry pointers stay read-only.
//! Only an open/create result may be closed, once, after the final call. Outputs
//! are aligned, writable, and disjoint. C strings are valid through the call.

use super::{Entry, Error, Header, Package, Source, field};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::ptr;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[repr(C)]
pub(super) struct Handle {
    pub(super) header: Header,
    entries: *const *const Entry,
    pub(super) source: *const u8,
    mode: u8,
    memory_size: u32,
}

impl Handle {
    pub(super) fn new(header: Header, entries: *const *const Entry, source: &Source) -> Self {
        let (source, mode, memory_size) = match source {
            Source::File(_, name) => (name.as_ptr().cast(), 3, 0),
            Source::Memory(data, size) => (*data, 4, *size),
            Source::Building(_) => (ptr::null(), 1, 0),
            Source::ReadWrite(file) => (file.as_ptr(), 5, 0),
        };
        Self {
            header,
            entries,
            source,
            mode,
            memory_size,
        }
    }
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    macro_rules! bind {
        ($($function:ident),+ $(,)?) => {
            $(if name == stringify!($function).as_bytes() {
                return Some($function as *const c_void);
            })+
        };
    }
    bind!(
        tefpkg_create_reserved_from_file,
        tefpkg_create_reserved_from_memory,
        tefpkg_save_file,
        tefpkg_save_memory_file,
        tefpkg_add_entry_from_memory,
        tefpkg_add_entry_from_file,
        tefpkg_sign_package,
        tefpkg_open_readonly,
        tefpkg_open_from_memory,
        tefpkg_close,
        tefpkg_extract_entry_to_memory,
        tefpkg_extract_entry_to_file,
        tefpkg_get_entry_info,
        tefpkg_get_entries_count,
        tefpkg_get_reserved_entries,
        tefpkg_verify_pkg,
        tefpkg_verify_entry,
        tefpkg_verify_signature,
    );
    None
}

fn status(result: Result<(), Error>) -> c_int {
    result.map_or_else(|e| e as c_int, |()| 0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_create_reserved_from_memory(
    reserved: u16,
    out: *mut *mut Package,
) -> c_int {
    if out.is_null() {
        return Error::Invalid as c_int;
    }
    status(Package::create(reserved, None).map(|pkg| {
        // SAFETY: SDK supplies one writable slot. close owns this Box.
        unsafe { out.write(Box::into_raw(pkg)) };
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_create_reserved_from_file(
    name: *const c_char,
    reserved: u16,
    out: *mut *mut Package,
) -> c_int {
    if name.is_null() || out.is_null() {
        return Error::Invalid as c_int;
    }
    // SAFETY: SDK lends a NUL-terminated path through fopen.
    let name = unsafe { CStr::from_ptr(name) };
    status(Package::create(reserved, Some(name)).map(|pkg| {
        // SAFETY: SDK supplies one writable slot. close owns this Box.
        unsafe { out.write(Box::into_raw(pkg)) };
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_add_entry_from_memory(
    pkg: Option<&mut Package>,
    codec: c_int,
    level: u8,
    data: *const u8,
    len: u32,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !data.is_null() && len <= i32::MAX as u32) else {
        return Error::InvalidArgument as c_int;
    };
    // SAFETY: SDK lends len initialized bytes, disjoint from the writable
    // package. Compression consumes the entire slice synchronously.
    let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
    status(pkg.add(bytes, codec, level))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_add_entry_from_file(
    pkg: Option<&mut Package>,
    name: *const c_char,
    codec: c_int,
    level: u8,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !name.is_null()) else {
        return Error::InvalidArgument as c_int;
    };
    // SAFETY: SDK lends a NUL-terminated source path through this call.
    let name = unsafe { CStr::from_ptr(name) };
    status(path(name).and_then(|p| pkg.add_file(p, codec, level)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_save_file(pkg: Option<&mut Package>, fingerprint: u64) -> c_int {
    status(
        pkg.ok_or(Error::InvalidArgument)
            .and_then(|p| p.save(fingerprint)),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_save_memory_file(
    name: *const c_char,
    pkg: Option<&mut Package>,
    fingerprint: u64,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !name.is_null()) else {
        return Error::InvalidArgument as c_int;
    };
    // SAFETY: SDK lends a NUL-terminated destination path until return.
    let name = unsafe { CStr::from_ptr(name) };
    status(path(name).and_then(|p| pkg.save_memory(p, fingerprint)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_sign_package(pkg: Option<&mut Package>, fingerprint: u64) -> c_int {
    status(
        pkg.ok_or(Error::InvalidArgument)
            .map(|p| p.sign(fingerprint)),
    )
}

fn path(name: &CStr) -> Result<&Path, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(Path::new(std::ffi::OsStr::from_bytes(name.to_bytes())))
    }
    #[cfg(windows)]
    {
        name.to_str().map(Path::new).map_err(|_| Error::Io)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_open_readonly(name: *const c_char, out: *mut *mut Package) -> c_int {
    if name.is_null() || out.is_null() {
        return Error::InvalidArgument as c_int;
    }
    // SAFETY: SDK supplies a NUL-terminated path and one aligned output slot.
    let name = unsafe { CStr::from_ptr(name) };
    status(path(name).and_then(Package::open).map(|pkg| {
        // SAFETY: publish only a fully initialized package. close owns its Box.
        unsafe { out.write(Box::into_raw(pkg)) };
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_open_from_memory(
    data: *const u8,
    len: u32,
    out: *mut *mut Package,
) -> c_int {
    if out.is_null()
        || data.is_null()
        || (len as usize) < size_of::<Header>()
        || (len as usize) > isize::MAX as usize
    {
        return Error::InvalidArgument as c_int;
    }
    // The SDK caller retains the entire immutable allocation through close.
    status(Package::parse(Source::Memory(data, len)).map(|pkg| {
        // SAFETY: SDK supplies an aligned pointer slot. close owns the Box.
        unsafe { out.write(Box::into_raw(pkg)) };
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_close(pkg: *mut Package) {
    if !pkg.is_null() {
        // SAFETY: only the owner of an open_* result may call close, once.
        unsafe { drop(Box::from_raw(pkg)) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_get_entry_info(
    pkg: Option<&Package>,
    index: u32,
    out: *mut *const Entry,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !out.is_null()) else {
        return Error::NotFound as c_int;
    };
    status(pkg.entry(index).map(|entry| {
        // SAFETY: output is a writable pointer slot. Entry stays in the
        // immutable packed table owned by this package through close.
        unsafe { out.write(entry) };
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_get_entries_count(pkg: Option<&Package>) -> u16 {
    pkg.map_or(0, |p| u16::from_le_bytes(field(&p.handle.header, 6)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_get_reserved_entries(pkg: Option<&Package>) -> u16 {
    pkg.map_or(0, |p| p.table.len() as u16)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_extract_entry_to_memory(
    pkg: Option<&Package>,
    index: u32,
    out: *mut *mut u8,
    len: *mut u32,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !out.is_null() && !len.is_null()) else {
        return Error::NotFound as c_int;
    };
    // SAFETY: outputs are disjoint, writable SDK slots. Never return a
    // dangling pointer when validation or decompression fails.
    unsafe {
        out.write(ptr::null_mut());
        len.write(0);
    }
    status(pkg.block(index).and_then(|block| {
        // SAFETY: this is a nonzero, checked length. The SDK consumer uses
        // free(), so decompress directly into an initialized C allocation.
        let data = unsafe { libc::calloc(block.size, 1) }.cast::<u8>();
        if data.is_null() {
            return Err(Error::Memory);
        }
        // SAFETY: this function uniquely owns all block.size bytes until
        // successful publication. A byte slice requires no extra alignment.
        let bytes = unsafe { std::slice::from_raw_parts_mut(data, block.size) };
        if let Err(e) = block.decode(bytes) {
            // SAFETY: this allocation has not been handed to the caller.
            unsafe { libc::free(data.cast()) };
            return Err(e);
        }
        // SAFETY: on success ownership passes to the SDK caller.
        unsafe {
            out.write(data);
            len.write(block.size as u32);
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_extract_entry_to_file(
    pkg: Option<&Package>,
    index: u32,
    name: *const c_char,
) -> c_int {
    let Some(pkg) = pkg.filter(|_| !name.is_null()) else {
        return Error::NotFound as c_int;
    };
    // SAFETY: SDK lends a NUL-terminated destination path for this call.
    let name = unsafe { CStr::from_ptr(name) };
    status(pkg.extract(index).and_then(|bytes| {
        std::fs::write(path(name)?, bytes)?;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_verify_pkg(pkg: Option<&Package>) -> c_int {
    status(
        pkg.ok_or(Error::InvalidArgument)
            .and_then(Package::verify_pkg),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_verify_entry(pkg: Option<&Package>, index: u32) -> c_int {
    status(
        pkg.ok_or(Error::NotFound)
            .and_then(|p| p.verify_entry(index)),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tefpkg_verify_signature(pkg: Option<&Package>, fingerprint: u64) -> c_int {
    status(
        pkg.ok_or(Error::InvalidArgument)
            .and_then(|p| p.verify_signature(fingerprint)),
    )
}
