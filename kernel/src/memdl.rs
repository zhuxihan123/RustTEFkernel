//! Android SDK dynamic library API (include/memdl/memdl.h).
//! Rust runtime owns a Library. SDK clients own a raw handle until memdl_close.

use libloading::{Library, os::unix};
use object::elf;
use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs::File,
    io::{self, Seek, Write},
    os::fd::{AsRawFd, FromRawFd},
    ptr,
    sync::atomic::{AtomicU64, Ordering},
};

const MEMDL_NOW: c_int = 0x1;
const MEMDL_LAZY: c_int = 0x2;
const MEMDL_LOCAL: c_int = 0x4;
const ANDROID_DLEXT_USE_LIBRARY_FD: u64 = 0x10;

// NDK android/dlext.h, including its unused fields.
#[repr(C)]
struct DlExtInfo {
    flags: u64,
    reserved_addr: *mut c_void,
    reserved_size: usize,
    relro_fd: c_int,
    library_fd: c_int,
    library_fd_offset: i64,
    library_namespace: *mut c_void,
}

#[link(name = "dl")]
unsafe extern "C" {
    fn android_dlopen_ext(name: *const c_char, flags: c_int, info: *const DlExtInfo)
    -> *mut c_void;
}

thread_local! {
    static ERROR: RefCell<CString> = RefCell::new(c"No error".to_owned());
}

fn set_error(message: &str) {
    ERROR.with(|error| {
        error
            .replace(CString::new(message).unwrap_or_else(|_| c"Invalid error message".to_owned()));
    });
}

fn linker_error() -> String {
    // SAFETY: dlerror returns NULL or a thread-local NUL-terminated string.
    // Copy it before the next dynamic linker call. The linker owns this buffer.
    unsafe {
        let error = libc::dlerror();
        if error.is_null() {
            return "Dynamic linker error".to_owned();
        }
        CStr::from_ptr(error).to_string_lossy().into_owned()
    }
}

fn dl_flags(flags: c_int) -> c_int {
    let when = if flags & MEMDL_NOW != 0 {
        libc::RTLD_NOW
    } else {
        libc::RTLD_LAZY
    };
    let scope = if flags & MEMDL_LOCAL != 0 {
        libc::RTLD_LOCAL
    } else {
        libc::RTLD_GLOBAL
    };
    when | scope
}

fn write_image(name: &CStr, bytes: &[u8]) -> io::Result<File> {
    // SAFETY: The NDK syscall takes a borrowed C string and an unsigned flag word.
    let fd = unsafe { libc::syscall(libc::SYS_memfd_create, name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The successful call returned a fresh descriptor. File is its sole owner.
    let mut file = unsafe { File::from_raw_fd(fd as c_int) };
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// The caller must trust the native image and keep all callbacks within the
/// loaded library's lifetime. The returned handle needs exactly one dlclose.
unsafe fn load(bytes: &[u8], flags: c_int) -> Result<*mut c_void, String> {
    static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1);
    if !bytes.starts_with(&elf::ELFMAG) {
        return Err("Android requires an ELF shared library".into());
    }
    // The linker uses the name for identity even with USE_LIBRARY_FD. A closed
    // fd number may be reused by the very next Loader in the enabled list.
    let id = NEXT_IMAGE.fetch_add(1, Ordering::Relaxed);
    let name = CString::new(format!("librusttef-{id}.so")).map_err(|e| e.to_string())?;
    let image = write_image(&name, bytes).map_err(|e| format!("Cannot prepare library: {e}"))?;
    let info = DlExtInfo {
        flags: ANDROID_DLEXT_USE_LIBRARY_FD,
        reserved_addr: ptr::null_mut(),
        reserved_size: 0,
        relro_fd: -1,
        library_fd: image.as_raw_fd(),
        library_fd_offset: 0,
        library_namespace: ptr::null_mut(),
    };
    // SAFETY: The filename, descriptor and NDK structure stay valid for this
    // call. The caller permits running the library's native constructors.
    let handle = unsafe { android_dlopen_ext(name.as_ptr(), dl_flags(flags), &info) };
    if handle.is_null() {
        Err(linker_error())
    } else {
        Ok(handle)
    }
}

/// # Safety
/// Only pass trusted native components. Their constructors and destructors
/// execute in the game process. Stop outstanding callbacks before dropping.
pub(crate) unsafe fn open_library(bytes: &[u8]) -> Result<Library, String> {
    // SAFETY: The caller accepts the native code. Library takes the only
    // dlclose obligation for this successful android_dlopen_ext call.
    unsafe { load(bytes, MEMDL_LAZY).map(|raw| unix::Library::from_raw(raw).into()) }
}

/// The SDK caller provides one borrowed, initialized byte range for 'a.
unsafe fn image<'a>(data: *const c_void, size: usize) -> Option<&'a [u8]> {
    if data.is_null() || size < 4 || size > isize::MAX as usize {
        set_error("Invalid data or size");
        return None;
    }
    // SAFETY: Caller supplies the live range. A byte slice needs no extra alignment.
    Some(unsafe { std::slice::from_raw_parts(data.cast(), size) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_open(data: *const c_void, size: usize, flags: c_int) -> *mut c_void {
    // SAFETY: The SDK caller keeps its trusted native image readable for this call.
    let Some(bytes) = (unsafe { image(data, size) }) else {
        return ptr::null_mut();
    };
    // SAFETY: SDK callers assume responsibility for constructors and memdl_close.
    unsafe { load(bytes, flags) }.unwrap_or_else(|error| {
        set_error(&error);
        ptr::null_mut()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_open_file(name: *const c_char, flags: c_int) -> *mut c_void {
    // SAFETY: SDK callers supply a borrowed C path or NULL for the main
    // program. They own the returned reference and trust native constructors.
    let handle = unsafe { libc::dlopen(name, dl_flags(flags)) };
    if handle.is_null() {
        set_error(&linker_error());
    }
    handle
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_sym(handle: *mut c_void, name: *const c_char) -> *mut c_void {
    if handle.is_null() || name.is_null() {
        set_error("Invalid handle or symbol");
        return ptr::null_mut();
    }
    // SAFETY: The SDK caller supplies a live handle and NUL-terminated name.
    // Resolved addresses are borrowed only until the caller closes the library.
    let address = unsafe { libc::dlsym(handle, name) };
    if address.is_null() {
        set_error(&linker_error());
    }
    address
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_close(handle: *mut c_void) -> c_int {
    if handle.is_null() {
        set_error("Invalid handle");
        return -1;
    }
    // SAFETY: Caller returns its live reference after all uses have ended.
    let status = unsafe { libc::dlclose(handle) };
    if status != 0 {
        set_error(&linker_error());
    }
    status
}

#[unsafe(no_mangle)]
extern "C" fn memdl_error() -> *const c_char {
    // Borrowed until another error on this thread or the thread exits.
    ERROR.with(|error| error.borrow().as_ptr())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_validate(data: *const c_void, size: usize) -> c_int {
    // SAFETY: The SDK caller lends its image for the duration of the format check.
    let Some(bytes) = (unsafe { image(data, size) }) else {
        return -1;
    };
    // This SDK query checks only the four-byte magic, including non-Android formats.
    match bytes {
        [0x7f, b'E', b'L', b'F', ..]
        | [b'M', b'Z', ..]
        | [0xfe, 0xed, 0xfa, 0xce | 0xcf, ..]
        | [0xce | 0xcf, 0xfa, 0xed, 0xfe, ..] => 0,
        _ => {
            set_error("Not a valid executable format");
            -1
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memdl_get_arch(data: *const c_void, size: usize) -> c_int {
    // SAFETY: The SDK caller lends its image for the duration of the query.
    let Some(bytes) = (unsafe { image(data, size) }) else {
        return 0;
    };
    if bytes.len() < 20 || !bytes.starts_with(&elf::ELFMAG) {
        return 0;
    }
    // EI_CLASS gives word size. Only e_machine distinguishes ARM64 from x86_64.
    let raw = [bytes[18], bytes[19]];
    let machine = match bytes[5] {
        elf::ELFDATA2LSB => u16::from_le_bytes(raw),
        elf::ELFDATA2MSB => u16::from_be_bytes(raw),
        _ => return 0,
    };
    match machine {
        elf::EM_386 => 1,
        elf::EM_X86_64 => 2,
        elf::EM_ARM => 3,
        elf::EM_AARCH64 => 4,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
extern "C" fn memdl_get_platform() -> c_int {
    2 // MEMDL_PLATFORM_ANDROID
}

pub(crate) fn symbol(name: &[u8]) -> Option<*const c_void> {
    Some(match name {
        b"memdl_open_file" => memdl_open_file as *const c_void,
        b"memdl_open" => memdl_open as *const c_void,
        b"memdl_sym" => memdl_sym as *const c_void,
        b"memdl_close" => memdl_close as *const c_void,
        b"memdl_error" => memdl_error as *const c_void,
        b"memdl_validate" => memdl_validate as *const c_void,
        b"memdl_get_arch" => memdl_get_arch as *const c_void,
        b"memdl_get_platform" => memdl_get_platform as *const c_void,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_only_is_not_an_architecture() {
        let bytes = elf::ELFMAG;
        let data = bytes.as_ptr().cast();
        // SAFETY: Each query borrows at most the initialized four-byte prefix.
        unsafe {
            assert_eq!(memdl_validate(data, 3), -1);
            assert_eq!(memdl_validate(data, 4), 0);
            assert_eq!(memdl_get_arch(data, 4), 0);
        }
    }

    #[test]
    fn distinguishes_arm64_and_x86_64_with_the_same_word_size() {
        let mut header = [0u8; 20];
        header[..4].copy_from_slice(&elf::ELFMAG);
        header[4] = elf::ELFCLASS64;
        header[5] = elf::ELFDATA2LSB;
        for (machine, sdk_id) in [(elf::EM_AARCH64, 4), (elf::EM_X86_64, 2)] {
            header[18..].copy_from_slice(&machine.to_le_bytes());
            // SAFETY: The SDK reads the borrowed header through e_machine.
            let arch = unsafe { memdl_get_arch(header.as_ptr().cast(), header.len()) };
            assert_eq!(arch, sdk_id);
        }
    }
}
