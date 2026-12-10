//! File operations: dry-run planner, executor with conflict/error handling, undo journal.
//! Platform services (Recycle Bin, fast copy, lock holders) come through [`platform::Platform`].

#![forbid(unsafe_code)]

pub mod batch;
pub mod compare;
pub mod du;
pub mod dups;
pub mod exec;
pub mod journal;
pub mod names;
pub mod osfs;
pub mod plan;
pub mod platform;
pub mod step;
pub mod textdiff;
pub mod verify;

#[cfg(test)]
mod testutil;
