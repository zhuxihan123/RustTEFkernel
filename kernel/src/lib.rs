#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_os = "android")]
mod android;
#[cfg(any(test, target_os = "android"))]
mod arrays;
#[cfg(any(test, target_os = "android"))]
mod binding;
#[cfg(any(test, target_os = "android"))]
mod content;
#[cfg(any(test, target_os = "android"))]
mod enabled;
#[cfg(any(test, target_os = "android"))]
mod il2cpp;
#[cfg(any(test, target_os = "android"))]
mod lifecycle;
#[cfg(target_os = "android")]
mod memdl;
#[cfg(any(test, target_os = "android"))]
mod package;
#[cfg(target_os = "android")]
mod runtime;
pub mod save;
#[cfg(any(test, target_os = "android"))]
mod sdk;

#[cfg(target_os = "android")]
use android::open as open_file;
#[cfg(all(test, not(target_os = "android")))]
use std::fs::File;
#[cfg(all(test, not(target_os = "android")))]
fn open_file(path: &std::path::Path) -> std::io::Result<File> {
    File::open(path)
}
