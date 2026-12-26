#![deny(clippy::undocumented_unsafe_blocks)]
#![cfg_attr(windows, allow(unsafe_code))]
#![cfg_attr(not(windows), forbid(unsafe_code))]

#[cfg(windows)]
pub mod appearance;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod com;
#[cfg(windows)]
pub mod context_menu;
#[cfg(windows)]
pub mod credentials;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
pub mod dragdrop;
#[cfg(windows)]
pub mod error;
pub mod fs;
#[cfg(windows)]
pub mod identity;
#[cfg(windows)]
pub mod media;
#[cfg(windows)]
pub mod network;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
pub mod random;
#[cfg(windows)]
pub mod search;
#[cfg(windows)]
pub mod shell_images;
#[cfg(windows)]
pub mod shell_menu;
#[cfg(windows)]
pub mod shell_path;
#[cfg(windows)]
pub mod shell_thread;
#[cfg(windows)]
pub mod storage;
#[cfg(windows)]
pub mod sync;
#[cfg(windows)]
pub mod system_info;
#[cfg(windows)]
pub mod tcp;
#[cfg(windows)]
pub mod uninstall_entry;
#[cfg(windows)]
pub mod window_input;
#[cfg(windows)]
pub mod wstr;

#[cfg(all(test, windows))]
mod testutil;
