#![deny(clippy::undocumented_unsafe_blocks)]
#![cfg_attr(not(windows), forbid(unsafe_code))]

#[cfg(windows)]
pub mod error;
pub mod fs;
#[cfg(windows)]
pub mod wstr;
