//! Creator-backed update publication and conservative receipt-based cleanup.

pub const MAX_PACKAGE_BYTES: usize = 512 * 1024 * 1024;

pub fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 40
        && version.chars().next().is_some_and(|c| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
}

#[cfg(windows)]
mod artifacts;
#[cfg(windows)]
mod cleanup;
#[cfg(windows)]
mod health;
#[cfg(windows)]
mod lifecycle;
#[cfg(windows)]
mod publication;
#[cfg(windows)]
pub use cleanup::{Cleanup, cleanup, retiring_versions};
#[cfg(windows)]
pub use health::{acknowledge_startup, startup_acknowledged};
#[cfg(windows)]
pub use lifecycle::{LIFECYCLE_DOCUMENT, LIFECYCLE_FILE, VersionUse, for_launch, use_version};
#[cfg(windows)]
pub use publication::publish_package;

#[cfg(all(test, windows))]
mod tests;
