//! Platform-neutral state and filesystem logic for Lucis Rover. No UI code lives here.

#![forbid(unsafe_code)]

pub mod entry;
pub mod error;
pub mod filter;
pub mod format;
pub mod fuzzy;
pub mod group;
pub mod history;
pub mod links;
pub mod listing;
pub mod pane;
pub mod path;
pub mod path_draft;
pub mod path_serde;
pub mod provider;
pub mod sort;
pub mod tabs;
pub mod tasks;
