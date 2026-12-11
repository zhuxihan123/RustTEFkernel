#![deny(unsafe_op_in_unsafe_fn)]

mod enabled;
mod ffi;
mod items;
#[cfg(not(test))]
mod lifecycle;
mod save;
