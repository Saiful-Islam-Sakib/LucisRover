#![forbid(unsafe_code)]

//! A clean-room instant file-name index in the spirit of Everything: every file on the local
//! drives in a compact in-memory table, searched with Everything-style syntax in milliseconds.
//!
//! - [`query`]: the search syntax (wildcards, `|`, `!`, `< >`, `ext:`, `size:`, `dm:`, …).
//! - [`store`]: the table itself, with parent/child links for paths and live updates.
//! - [`walk`]: builds or refreshes the table by reading folders in parallel at low priority.
//! - [`ntfs`]: fast enumeration of an NTFS volume's MFT (needs administrator rights).
//! - [`cache`]: saves the table so the next start is instant.

pub mod cache;
pub mod ntfs;
pub mod query;
pub mod store;
pub mod walk;
